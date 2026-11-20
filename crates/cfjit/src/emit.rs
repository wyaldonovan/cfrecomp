//! MIPS block -> Cranelift IR -> native code.

use crate::ctx::JitCtx;
use crate::helpers;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, Signature};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Linkage, Module};
use vr4300::{decode, Op};

/// A compiled block: `extern "C" fn(*mut JitCtx)`.
pub type BlockFn = unsafe extern "C" fn(*mut JitCtx);

/// One instruction of a block, at its guest address.
#[derive(Debug, Clone, Copy)]
pub struct Insn {
    pub pc: u64,
    pub word: u32,
}

/// The instructions of the block starting at `pc`, by the shared rule: up to
/// a branch and its delay slot, an instruction that always leaves (syscall,
/// break, eret, unknown), or `BLOCK_MAX` instructions.
pub fn block_shape(pc: u64, fetch: impl Fn(u64) -> Option<u32>) -> Vec<Insn> {
    let mut out = Vec::new();
    let mut a = pc;
    loop {
        let Some(word) = fetch(a) else { break };
        let op = decode(word);
        out.push(Insn { pc: a, word });
        if op.is_branch() {
            if let Some(slot) = fetch(a.wrapping_add(4)) {
                out.push(Insn { pc: a.wrapping_add(4), word: slot });
            }
            break;
        }
        if matches!(op, Op::Syscall | Op::Break | Op::Eret | Op::Unknown(_)) {
            break;
        }
        if out.len() as u32 >= cfinterp::BLOCK_MAX {
            break;
        }
        a = a.wrapping_add(4);
    }
    out
}

pub struct Compiler {
    module: JITModule,
    ctx: Context,
    fctx: FunctionBuilderContext,
    count: u64,
}

impl Default for Compiler {
    fn default() -> Self {
        Self::new()
    }
}

impl Compiler {
    pub fn new() -> Compiler {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("known flag");
        flags.set("is_pic", "false").expect("known flag");
        let isa = cranelift_native::builder()
            .expect("this CPU is supported by Cranelift")
            .finish(settings::Flags::new(flags))
            .expect("a valid ISA");
        let module = JITModule::new(JITBuilder::with_isa(isa, cranelift_module::default_libcall_names()));
        let ctx = module.make_context();
        Compiler { module, ctx, fctx: FunctionBuilderContext::new(), count: 0 }
    }

    /// Blocks compiled so far.
    pub fn compiled(&self) -> u64 {
        self.count
    }

    pub fn compile(&mut self, insns: &[Insn]) -> BlockFn {
        let ptr = self.module.target_config().pointer_type();
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(ptr));
        self.ctx.func.signature = sig.clone();

        let mut exec_sig = Signature::new(self.module.isa().default_call_conv());
        exec_sig.params.extend([AbiParam::new(ptr), AbiParam::new(types::I64), AbiParam::new(types::I32), AbiParam::new(types::I32)]);
        exec_sig.returns.push(AbiParam::new(types::I32));
        let mut end_sig = Signature::new(self.module.isa().default_call_conv());
        end_sig.params.push(AbiParam::new(ptr));

        let mut b = FunctionBuilder::new(&mut self.ctx.func, &mut self.fctx);
        let exec_ref = b.import_signature(exec_sig);
        let end_ref = b.import_signature(end_sig);
        let entry = b.create_block();
        let exit = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let ctxv = b.block_params(entry)[0];

        let mut i = 0;
        let mut ended = false;
        while i < insns.len() {
            let insn = insns[i];
            let is_branch = decode(insn.word).is_branch();
            let f = b.ins().iconst(ptr, helpers::helper_exec as usize as i64);
            let pcv = b.ins().iconst(types::I64, insn.pc as i64);
            let wv = b.ins().iconst(types::I32, insn.word as i32 as i64);
            let dv = b.ins().iconst(types::I32, 0);
            let call = b.ins().call_indirect(exec_ref, f, &[ctxv, pcv, wv, dv]);
            let r = b.inst_results(call)[0];
            if is_branch && i + 1 < insns.len() {
                // BRANCH: run the slot, then go to the target; otherwise leave.
                let slot_blk = b.create_block();
                let is_branch_v = b.ins().icmp_imm(IntCC::Equal, r, helpers::BRANCH as i64);
                b.ins().brif(is_branch_v, slot_blk, &[], exit, &[]);
                b.switch_to_block(slot_blk);
                let slot = insns[i + 1];
                let f = b.ins().iconst(ptr, helpers::helper_exec as usize as i64);
                let pcv = b.ins().iconst(types::I64, slot.pc as i64);
                let wv = b.ins().iconst(types::I32, slot.word as i32 as i64);
                let dv = b.ins().iconst(types::I32, 1);
                let call = b.ins().call_indirect(exec_ref, f, &[ctxv, pcv, wv, dv]);
                let r2 = b.inst_results(call)[0];
                let to_target = b.create_block();
                let left = b.ins().icmp_imm(IntCC::Equal, r2, helpers::LEAVE as i64);
                b.ins().brif(left, exit, &[], to_target, &[]);
                b.switch_to_block(to_target);
                let f = b.ins().iconst(ptr, helpers::helper_end_branch as usize as i64);
                b.ins().call_indirect(end_ref, f, &[ctxv]);
                b.ins().jump(exit, &[]);
                ended = true;
                break;
            }
            // Anything but NEXT leaves the block.
            let next = b.create_block();
            b.ins().brif(r, exit, &[], next, &[]);
            b.switch_to_block(next);
            i += 1;
        }
        // Fell off the end (BLOCK_MAX): `pc` is already past the last one.
        if !ended {
            b.ins().jump(exit, &[]);
        }
        b.switch_to_block(exit);
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize();

        let name = format!("block{}", self.count);
        self.count += 1;
        let id = self.module.declare_function(&name, Linkage::Local, &sig).expect("declare block");
        self.module.define_function(id, &mut self.ctx).expect("compile block");
        self.module.clear_context(&mut self.ctx);
        self.module.finalize_definitions().expect("finalize block");
        let code = self.module.get_finalized_function(id);
        // SAFETY: the function was built with exactly this signature.
        unsafe { std::mem::transmute::<*const u8, BlockFn>(code) }
    }
}
