//! Clay Fighter: Sculptor's Cut, run from the player's own ROM.
//!
//! Headless: `cfgame --rom <path> --headless --frames <n> [--shot <png>]
//! [--shot-every <k>] [--wav <path>] [--press <from>-<to>:<hexbits>]...`
//!
//! Scripted: `cfgame --rom <path> --headless --script <file> [--shots <dir>]`
//! plays an input script (see `script.rs`) for its length and writes
//! `<dir>/<checkpoint name>.png` at each of its checkpoints. `--dump-glyphs
//! <dir>` writes every texture drawn as a screen-aligned rectangle at the
//! checkpoints, with `index.txt`, for authoring `render/glyphs.toml`; the
//! textures are the game's, so the directory belongs in `build/`.
//! `--sharp-text` redraws the game's letters from the vector fonts in
//! screenshots (the window follows the Text setting instead). `--unlock-all`
//! makes every secret fighter selectable (the window follows the Game setting).
//!
//! Online: `--host` or `--join <code>` (both `--loopback` on one PC) with `--script` plays
//! the script against another instance, each side its own player's part,
//! and prints checksums to compare (`--delay <frames>`, default 2).
//!
//! Engines: the recompiler by default; `--interpret` runs the reference
//! interpreter, `--verify` checks every recompiled block against it.

// Double-clicked, a release build opens only its window, no console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cfgame::script::Script;
use cfgame::{png, wav, window};
use n64rom::Rom;
use n64rt::{Executor, Interp, Machine, PadState};
use std::collections::HashSet;
use std::process::ExitCode;

struct Args {
    rom: String,
    headless: bool,
    frames: u64,
    shot: Option<String>,
    shot_every: Option<u64>,
    wav: Option<String>,
    /// (first frame, last frame, buttons) held on controller 1.
    presses: Vec<(u64, u64, u16)>,
    /// `--scale`: headless render scale, or a one-run override in the window.
    scale: Option<u32>,
    engine: Engine,
    script: Option<Script>,
    shots: Option<String>,
    dump_glyphs: Option<String>,
    sharp_text: bool,
    unlock_all: bool,
    /// `--draw-dump`: print every draw command's kind, projection and
    /// screen bounds at each checkpoint (for the widescreen study).
    draw_dump: bool,
    /// `--wide`: render screenshots 16:9 (see `render::Aspect`).
    wide: bool,
    /// `--hud-edges`: with `--wide`, push corner HUD pieces to the edges.
    hud_edges: bool,
    /// `--host` / `--join <code>`: play the script online against another
    /// instance (each side plays its own player's part of the script).
    host: bool,
    join: Option<String>,
    /// `--loopback`: host on 127.0.0.1 only (two instances on one PC).
    loopback: bool,
    /// `--delay <frames>`: online input delay.
    delay: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Recompiled,
    Interpreter,
    Verify,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        rom: String::new(),
        headless: false,
        frames: 600,
        shot: None,
        shot_every: None,
        wav: None,
        presses: Vec::new(),
        scale: None,
        engine: Engine::Recompiled,
        script: None,
        shots: None,
        dump_glyphs: None,
        sharp_text: false,
        unlock_all: false,
        draw_dump: false,
        wide: false,
        hud_edges: false,
        host: false,
        join: None,
        loopback: false,
        delay: 2,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--rom" => a.rom = val()?,
            "--headless" => a.headless = true,
            "--interpret" => a.engine = Engine::Interpreter,
            "--verify" => a.engine = Engine::Verify,
            "--frames" => a.frames = val()?.parse().map_err(|e| format!("--frames: {e}"))?,
            "--shot" => a.shot = Some(val()?),
            "--shot-every" => a.shot_every = Some(val()?.parse().map_err(|e| format!("--shot-every: {e}"))?),
            "--wav" => a.wav = Some(val()?),
            "--script" => {
                let path = val()?;
                let text = std::fs::read_to_string(&path).map_err(|e| format!("--script {path}: {e}"))?;
                a.script = Some(Script::parse(&text).map_err(|e| format!("{path}: {e}"))?);
            }
            "--shots" => a.shots = Some(val()?),
            "--dump-glyphs" => a.dump_glyphs = Some(val()?),
            "--sharp-text" => a.sharp_text = true,
            "--unlock-all" => a.unlock_all = true,
            "--draw-dump" => a.draw_dump = true,
            "--wide" => a.wide = true,
            "--hud-edges" => a.hud_edges = true,
            "--host" => a.host = true,
            "--join" => a.join = Some(val()?),
            "--loopback" => a.loopback = true,
            "--delay" => a.delay = val()?.parse().map_err(|e| format!("--delay: {e}"))?,
            "--scale" => {
                let k: u32 = val()?.parse().map_err(|e| format!("--scale: {e}"))?;
                if !(1..=render::MAX_SCALE).contains(&k) {
                    return Err(format!("--scale must be 1 to {}", render::MAX_SCALE));
                }
                a.scale = Some(k);
            }
            "--press" => {
                let v = val()?;
                let (range, bits) = v.split_once(':').ok_or("--press wants from-to:hexbits")?;
                let (from, to) = range.split_once('-').ok_or("--press wants from-to:hexbits")?;
                a.presses.push((
                    from.parse().map_err(|e| format!("--press: {e}"))?,
                    to.parse().map_err(|e| format!("--press: {e}"))?,
                    u16::from_str_radix(bits, 16).map_err(|e| format!("--press: {e}"))?,
                ));
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if let Some(s) = &a.script {
        a.frames = s.length();
    }
    if a.rom.is_empty() && a.headless {
        return Err("--headless needs --rom <path to your Clay Fighter: Sculptor's Cut ROM>".into());
    }
    Ok(a)
}

fn pads_for(a: &Args, frame: u64) -> [PadState; 4] {
    if let Some(s) = &a.script {
        return s.pads(frame);
    }
    let mut pads = [PadState::default(); 4];
    for &(from, to, bits) in &a.presses {
        if (from..=to).contains(&frame) {
            pads[0].buttons |= bits;
        }
    }
    pads
}

/// A release build has no console of its own: started from a terminal, it
/// writes there all the same.
fn attach_console() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        // SAFETY: a plain Win32 call; u32::MAX means the parent's console.
        unsafe { AttachConsole(u32::MAX) };
    }
}

fn main() -> ExitCode {
    attach_console();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cfgame: {e}");
            return ExitCode::from(2);
        }
    };
    if !args.headless {
        // The window checks the ROM itself and asks for one when needed.
        let settings_path = cfgame::settings::settings_path();
        let (settings, notices) = cfgame::settings::Settings::load(&settings_path);
        for n in &notices {
            eprintln!("cfgame: settings: {n}");
        }
        let engine = match args.engine {
            Engine::Recompiled => window::Engine::Recompiled,
            Engine::Interpreter => window::Engine::Interpreter,
            Engine::Verify => window::Engine::Verify,
        };
        let rom = (!args.rom.is_empty()).then(|| std::path::PathBuf::from(&args.rom));
        let opts = window::Options { rom, engine, settings, settings_path, notices, scale_override: args.scale };
        return match window::run(opts) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("cfgame: {e}");
                ExitCode::from(1)
            }
        };
    }
    let rom = match Rom::open(args.rom.as_ref()).and_then(|r| r.check_clay_fighter().map(|_| r)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cfgame: {e}");
            return ExitCode::from(1);
        }
    };
    if !rom.is_known_good() {
        eprintln!(
            "cfgame: warning: this ROM is not the known good dump of Clay Fighter: Sculptor's Cut (USA), code NC2E; \
             it may be a bad or modified dump, and online play will refuse it"
        );
    }
    let rom_id = rom.identity();
    let mut m = match Machine::boot(rom) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("cfgame: {e}");
            return ExitCode::from(1);
        }
    };
    let compile_started = std::time::Instant::now();
    let mut exec: Box<dyn Executor> = match args.engine {
        Engine::Recompiled => {
            let mut jit = cfjit::Jit::chained();
            jit.precompile(&mut m.bus, m.entry);
            Box::new(jit)
        }
        Engine::Interpreter => Box::new(Interp),
        Engine::Verify => Box::new(cfjit::Verify::new()),
    };
    let compile_secs = compile_started.elapsed().as_secs_f64();
    if args.host || args.join.is_some() {
        return online(&args, &mut m, exec.as_mut(), rom_id);
    }
    if let Some(s) = &args.script {
        m.bus.pif.present = s.ports();
    }
    if let Some(dir) = &args.shots {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("cfgame: could not make {dir}: {e}");
            return ExitCode::from(1);
        }
    }
    let mut gpu = if args.shot.is_some() || args.shots.is_some() {
        let aspect = if args.wide { render::Aspect::Wide } else { render::Aspect::Native };
        match render::Headless::with_aspect(args.scale.unwrap_or(2), aspect) {
            Ok(mut h) => {
                h.renderer.set_text_replacement(args.sharp_text);
                h.renderer.set_hud(if args.hud_edges { render::Hud::Edges } else { render::Hud::Centre });
                Some(h)
            }
            Err(e) => {
                eprintln!("cfgame: screenshots need a GPU: {e}");
                return ExitCode::from(1);
            }
        }
    } else {
        None
    };
    let shot_name = |frame: u64| -> String {
        let base = args.shot.clone().unwrap_or_default();
        match args.shot_every {
            Some(_) => {
                let (stem, ext) = base.rsplit_once('.').unwrap_or((&base, "png"));
                format!("{stem}_{frame:05}.{ext}")
            }
            None => base,
        }
    };
    let mut glyphs = GlyphDump::default();
    let started = std::time::Instant::now();
    let mut origins = HashSet::new();
    let mut origin_changes = 0u64;
    let mut last_origin = 0u32;
    let mut samples = 0usize;
    let mut audio: Vec<i16> = Vec::new();
    let mut audio_rate = 0u32;
    let (mut tris, mut texrects, mut fills, mut cimgs, mut synced) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for f in 0..args.frames {
        if args.unlock_all {
            cfgame::game::apply(&mut m.bus.rdram, &cfgame::game::UNLOCK_ALL);
        }
        let out = m.run_frame_with(pads_for(&args, f), exec.as_mut());
        for l in &out.draws {
            synced += l.full_sync as usize;
            for c in &l.cmds {
                match c {
                    rsp_gfx::DrawCmd::Tris { verts, .. } => tris += verts.len() / 3,
                    rsp_gfx::DrawCmd::TexRect { .. } => texrects += 1,
                    rsp_gfx::DrawCmd::FillRect { .. } => fills += 1,
                    rsp_gfx::DrawCmd::SetColorImage { .. } => cimgs += 1,
                }
            }
        }
        if let (true, Some(s)) = (args.draw_dump, &args.script) {
            for (_, name) in s.checkpoints().iter().filter(|c| c.0 == f + 1) {
                draw_dump(&out.draws, name);
            }
        }
        if let (Some(_), Some(s)) = (&args.dump_glyphs, &args.script) {
            for (_, name) in s.checkpoints().iter().filter(|c| c.0 == f + 1) {
                glyphs.add(&out.draws, name);
            }
        }
        if out.vi.origin != last_origin {
            origin_changes += 1;
            last_origin = out.vi.origin;
        }
        origins.insert(out.vi.origin);
        samples += out.samples.len();
        {
            audio.extend_from_slice(&out.samples);
            if out.sample_rate != 0 {
                audio_rate = out.sample_rate;
            }
        }
        if let Some(g) = gpu.as_mut() {
            g.frame(&out.draws, &out.vi, &out.fb);
            let last = f + 1 == args.frames;
            let due = args.shot.is_some()
                && match args.shot_every {
                    Some(k) => (f + 1) % k.max(1) == 0 || last,
                    None => last,
                };
            if let (Some(dir), Some(s)) = (&args.shots, &args.script) {
                for (_, name) in s.checkpoints().iter().filter(|c| c.0 == f + 1) {
                    let (w, h, rgba) = g.capture();
                    let path = format!("{dir}/{name}.png");
                    if let Err(e) = png::write(&path, w, h, &rgba) {
                        eprintln!("cfgame: could not write {path}: {e}");
                    }
                }
            }
            if due {
                let (w, h, rgba) = g.capture();
                let name = shot_name(f + 1);
                if let Err(e) = png::write(&name, w, h, &rgba) {
                    eprintln!("cfgame: could not write {name}: {e}");
                }
            }
        }
    }
    let secs = started.elapsed().as_secs_f64();
    println!("engine         {:?} (start-up compile {compile_secs:.2} s)", args.engine);
    println!("frames         {}", m.frame);
    println!("instructions   {}", m.cpu.cycles);
    println!("speed          {:.1} frames/s ({:.1} M instructions/s)", m.frame as f64 / secs, m.cpu.cycles as f64 / secs / 1e6);
    println!("unimplemented  {}", m.cpu.unimplemented);
    println!("unmapped       {}", m.bus.unmapped);
    println!("vi acks        {}", m.bus.vi_acks);
    println!("vi origins     {} distinct, {} changes", origins.len(), origin_changes);
    println!("rsp tasks      gfx {} audio {} other {}", m.bus.rsp.gfx_tasks, m.bus.rsp.audio_tasks, m.bus.rsp.other_tasks);
    println!("draws          {tris} triangles, {texrects} texrects, {fills} fills, {cimgs} color images; {synced} lists full-synced");
    for (u, f) in &m.bus.rsp.ucodes_seen {
        println!("ucode          {u:?} from frame {f}");
    }
    println!("audio samples  {samples} at {audio_rate} Hz");
    if audio_rate != 0 {
        // Loudness per second, to check there is sound without listening.
        let per_sec = audio_rate as usize * 2;
        let rms: Vec<String> = audio
            .chunks(per_sec)
            .map(|c| {
                let sq: f64 = c.iter().map(|&s| (s as f64) * (s as f64)).sum();
                format!("{:.0}", (sq / c.len().max(1) as f64).sqrt())
            })
            .collect();
        println!("audio rms/s    {}", rms.join(" "));
    }
    if let Some(path) = &args.wav {
        if let Err(e) = wav::write(path, &audio, audio_rate.max(1)) {
            eprintln!("cfgame: could not write {path}: {e}");
        }
    }
    if let Some(dir) = &args.dump_glyphs {
        match glyphs.write(dir) {
            Ok(n) => println!("glyphs         {n} textures written to {dir}"),
            Err(e) => eprintln!("cfgame: could not write glyphs to {dir}: {e}"),
        }
    }
    println!("pc             {:08X}", m.cpu.pc() as u32);
    ExitCode::SUCCESS
}

/// One line per draw command: what it is, whether it is perspective
/// geometry, its screen bounds and scissor. Consecutive commands of the same
/// kind are merged into one line with a count.
fn draw_dump(lists: &[rsp_gfx::DrawList], checkpoint: &str) {
    use rsp_gfx::DrawCmd;
    println!("== {checkpoint}");
    for (li, l) in lists.iter().enumerate() {
        println!("list {li} color_image {:08X} width {}", l.color_image, l.width);
        for c in &l.cmds {
            let (kind, b, st) = match c {
                DrawCmd::Tris { verts, state } => {
                    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                    for v in verts {
                        b = [b[0].min(v.x), b[1].min(v.y), b[2].max(v.x), b[3].max(v.y)];
                    }
                    (format!("tris{}{}", verts.len() / 3, if state.persp { " P" } else { " O" }), b, state)
                }
                DrawCmd::TexRect { x0, y0, x1, y1, state, .. } => ("texrect".to_string(), [*x0, *y0, *x1, *y1], state),
                DrawCmd::FillRect { x0, y0, x1, y1, state, .. } => {
                    ("fill".to_string(), [*x0 as f32, *y0 as f32, *x1 as f32, *y1 as f32], state)
                }
                DrawCmd::SetColorImage { addr, width, .. } => {
                    println!("  cimg {addr:08X} w{width}");
                    continue;
                }
            };
            println!(
                "  {kind:10} x {:7.1}..{:7.1} y {:6.1}..{:6.1} tex {} sc {:?} cyc {}",
                b[0],
                b[2],
                b[1],
                b[3],
                st.tex.as_ref().map(|t| format!("{}x{}#{:016X}", t.width, t.height, t.key)).unwrap_or("-".into()),
                st.scissor,
                (st.other_h >> 20) & 3
            );
        }
    }
}

/// Textures drawn as screen-aligned rectangles, for authoring the glyph table.
#[derive(Default)]
struct GlyphDump {
    seen: std::collections::BTreeMap<u64, (rsp_gfx::TextureRef, u64, Vec<String>, std::collections::BTreeSet<String>)>,
}

impl GlyphDump {
    fn add(&mut self, lists: &[rsp_gfx::DrawList], checkpoint: &str) {
        for c in lists.iter().flat_map(|l| &l.cmds) {
            let (rsp_gfx::DrawCmd::Tris { state, .. } | rsp_gfx::DrawCmd::TexRect { state, .. }) = c else { continue };
            let Some(tex) = &state.tex else { continue };
            let boxes = render::text::glyph_boxes(c);
            if boxes.is_empty() {
                continue;
            }
            let e = self.seen.entry(tex.key).or_insert_with(|| (tex.clone(), 0, Vec::new(), Default::default()));
            e.1 += boxes.len() as u64;
            for b in boxes {
                e.3.insert(format!("{checkpoint}@y{}", b.screen[1] as i32));
                if e.2.len() < 6 {
                    let [x0, y0, x1, y1] = b.screen;
                    e.2.push(format!("{checkpoint}:{x0},{y0}-{x1},{y1}@{},{}", b.s, b.t));
                }
            }
        }
    }

    fn write(&self, dir: &str) -> std::io::Result<usize> {
        std::fs::create_dir_all(dir)?;
        let mut index = String::new();
        for (key, (tex, n, boxes, places)) in &self.seen {
            png::write(&format!("{dir}/{key:016X}.png"), tex.width, tex.height, &tex.rgba)?;
            let places: Vec<&str> = places.iter().map(String::as_str).collect();
            index.push_str(&format!("{key:016X} {}x{} {n} {} at {}\n", tex.width, tex.height, boxes.join(" "), places.join(",")));
        }
        std::fs::write(format!("{dir}/index.txt"), index)?;
        Ok(self.seen.len())
    }
}

/// Headless online play against another instance: connects (printing the
/// join code when hosting), then plays this side's part of the script for
/// its length, printing the checksum every 100 frames of the confirmed
/// timeline so two instances can be compared.
fn online(args: &Args, m: &mut Machine, exec: &mut dyn Executor, rom: [u8; 32]) -> ExitCode {
    use cfgame::lobby::{Lobby, View};
    use std::io::Write;
    use std::time::{Duration, Instant};
    let Some(script) = &args.script else {
        eprintln!("cfgame: --host and --join need --script");
        return ExitCode::from(2);
    };
    let hello = netplay::Hello { protocol: netplay::PROTOCOL, build: env!("CFGAME_BUILD").into(), rom, key: 0, name: String::new() };
    let mut lobby = Lobby::new(hello, Some(args.delay), std::env::current_dir().unwrap_or_default());
    let on_loopback = |s: &std::net::UdpSocket| -> Result<std::net::SocketAddrV4, String> {
        Ok(std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port()))
    };
    if let Some(code) = &args.join {
        let joined = if args.loopback {
            lobby.join_with(code, move |key| {
                let s = netplay::bind_any().map_err(|e| e.to_string())?;
                let here = on_loopback(&s)?;
                Ok(cfgame::lobby::Joiner { socket: s, reply: Some(netplay::JoinCode { public: here, lan: here, key }) })
            })
        } else {
            lobby.join(code)
        };
        if let Err(e) = joined {
            eprintln!("cfgame: {e}");
            return ExitCode::from(1);
        }
    } else if args.loopback {
        lobby.host_with(move || {
            let s = netplay::bind_any().map_err(|e| e.to_string())?;
            let here = on_loopback(&s)?;
            let code = netplay::JoinCode { public: here, lan: here, key: netplay::random_key() };
            Ok(cfgame::lobby::Hosted { socket: s, code, note: None, mapping: None })
        });
    } else if let Err(e) = lobby.host() {
        eprintln!("cfgame: {e}");
        return ExitCode::from(1);
    }
    let started = Instant::now();
    let mut shown = false;
    let role = loop {
        if let Some(r) = lobby.poll() {
            break r;
        }
        match lobby.view() {
            View::Hosting { code, note, .. } if !shown => {
                println!("join code: {code}");
                if let Some(n) = note {
                    println!("{n}");
                }
                let _ = std::io::stdout().flush();
                shown = true;
            }
            View::Failed { message } => {
                eprintln!("cfgame: {message}");
                return ExitCode::from(1);
            }
            _ => {}
        }
        if started.elapsed() > Duration::from_secs(120) {
            eprintln!("cfgame: nobody joined within two minutes");
            return ExitCode::from(1);
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    println!("connected as {role:?}");
    let session = lobby.session().expect("a session");
    session.trace = Some(Default::default());
    let goal = script.length();
    // Keep going a while past the goal so the other side can finish too.
    let linger = goal + 240;
    while m.frame < linger {
        let local: cfgame::online::NetPad = script.pads(m.frame)[role.player()].into();
        let t = session.tick(local, m, exec);
        if let Some(end) = t.ended {
            if m.frame < goal {
                eprintln!("cfgame: {}", end.message());
                return ExitCode::from(1);
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    session.leave();
    let trace = session.trace.take().unwrap_or_default();
    for f in (100..goal).step_by(100) {
        match trace.get(&f) {
            Some(c) => println!("frame {f} checksum {c:032x}"),
            None => println!("frame {f} not run"),
        }
    }
    println!("ping {:?} ms", session.ping_ms());
    lobby.shutdown();
    ExitCode::SUCCESS
}
