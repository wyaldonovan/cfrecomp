# Milestone 3: Runs Nice and Clean — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The recompiled game plays like a finished PC game: controllers work, every screen draws right, the picture is sharp at any resolution with sharp text, settings and controls live in an Esc menu and are remembered, and a first-time player only has to point it at their ROM.

**Architecture:** Five strands on the milestone 2 engine. (1) Input: the PIF answers controller reads on every frame (today it answers only the first). (2) A scripted-session harness drives the game headless through attract, menus, a VS match and arcade, checking machine health and engine agreement at named checkpoints; the screenshots it writes (git-ignored) are surveyed for drawing faults, each fixed with a unit test. (3) A `Settings` file beside the executable feeds video, audio, controls and text options. (4) An egui overlay (Esc) edits them live. (5) Font textures are recognised by content hash and their glyphs redrawn from a shipped OFL font at output resolution.

**Tech Stack:** Rust 1.88 (do not upgrade). Existing: wgpu 25, winit 0.30, gilrs 0.11, cpal 0.15. New, all MIT/Apache/Zlib and building on 1.88: `egui`, `egui-wgpu`, `egui-winit` 0.32 (wgpu 25 / winit 0.30), `serde` 1 + `toml` 0.8, `fontdue` 0.9, `rfd` 0.15 (native file dialog). If a version needs newer Rust, take the newest that builds and ledger it.

**Spec:** `cfrecomp/docs/superpowers/specs/2026-11-19-clayfighter-recomp-design.md` (milestone 3: "Plays start to finish; high resolution, sharp text, settings, controls, controllers, first-run build from the ROM").

**Recon (2026-11-20, headless, recompiled):** 7200 frames with presses: no unimplemented instructions, no unmapped accesses, 108 fps with 2x rendering. **Input is broken since milestone 1:** the game writes its controller command block to the PIF once (SI write DMA) and from then on only reads it back (SI read DMA, every frame); our PIF runs commands only on the write, so the game sees frame one's pads forever and Start is ignored. With commands also run on the read (a throwaway spike, reverted), Start and A go from the title through character and arena select into a fight with HUD, health bars and timer, and Start pauses. The menus and attract mode draw well; two faults seen: the attract clapperboard (about frame 800) has a solid black middle, and a large dark polygon covers part of the intro story screen (about frame 4400).

**Deviations from the spec, on purpose (the user is told at hand-off):**
1. *No code file on disk* (as in milestone 2). The "first-run build" is: pick the ROM, check it, remember it; each start compiles in memory in about 2.2 s behind a "building" screen. Caching machine code would need relocatable code (helper addresses are absolute) for a 2-second saving.
2. *Arcade mode to the credits is checked by the user's play-through,* not by a script: beating the CPU opponents with fixed inputs is not reliable. Scripts cover attract, every menu, a full VS match to its result screen, arcade's first fight, its continue screen, and options.
3. *The Esc menu pauses the game.* Online behaviour (the menu must not pause a shared match) belongs to milestone 5.

## Global Constraints

- Windows 11 x86-64. Rust 1.88 (`rust-version = "1.88"`, resolver 3); never upgrade the toolchain. Cargo at `%USERPROFILE%\.cargo\bin`.
- Branch `cfrecomp-m3` in worktree `C:\Users\admin\Desktop\Monogame\pj2-cfrecomp-m3` (made from `cfrecomp-m2`). pj2 has no remote; never push.
- MIT for our code; dependencies MIT / Apache-2.0 / BSD / zlib; fonts OFL (ship `OFL.txt` beside the font). No GPL.
- Nothing from the ROM committed: no ROM bytes, screenshots, glyph images, texture dumps or WAVs. They go in git-ignored `build/` or `out/`. Committed: our scripts, our glyph table (texture hashes and character mappings only), our font.
- Determinism: same ROM + same inputs = same `state_hash()` in both engines. Settings, the overlay and text replacement act only on presentation and input, never on emulated state except through the controller pads.
- Never open windows, grab focus or send key presses on the desktop as a test. Window behaviour is tested through pure functions and headless rendering; the live window is the user's play-test in Task 10.
- ROM tests read `CF_ROM`, are `#[ignore]`d, fail without it, and run in the foreground with a timeout.
- Use the Write tool for files containing apostrophes. Python edit scripts must detect and keep each file's line endings (several files are CRLF).
- Commits: one per task, `feat(cfrecomp): ...` / `fix(cfrecomp): ...`, ending `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **A gamepad unplugged or plugged in mid-fight:** no crash; that player's pad goes neutral, then works again on reconnect, in the same player slot. Test in Task 6.
2. **The window minimised, resized to an extreme shape, or moved to a monitor with a different scale:** the picture stays centred at the chosen aspect, never a zero-size texture or a crash; "match window" never exceeds 8x. Test in Task 5.
3. **A settings file edited by hand or left by an older build** (bad values, unknown keys, missing sections, not TOML at all): what is bad falls back to defaults with a notice, nothing crashes, and the file is not overwritten until the player changes a setting. Test in Task 4.
4. **A remembered ROM that moved, was replaced by another game, a PAL copy, a bad dump, or a `.v64`/`.n64` byte order:** a plain-words message and the picker again (byte-swapped copies of the right game just work). Test in Task 9.
5. **Conflicting bindings** (one key bound to two controls, or for both players): the newest binding wins and the menu says what it replaced; Esc can never be rebound. Test in Task 6.

---

## File Structure

```
cfrecomp/crates/
  n64rt/src/bus.rs, pif.rs     SI read DMA runs the PIF commands
  cfgame/src/script.rs         input scripts: parse, pads for a frame, checkpoints
  cfgame/src/settings.rs       Settings (serde), load with notices, save, path beside the exe
  cfgame/src/controls.rs       bindings for keyboard and gamepads, two players (replaces input.rs mapping)
  cfgame/src/overlay.rs        egui Esc menu: pages, rebinding, applies Settings
  cfgame/src/firstrun.rs       ROM picker, ROM check in plain words, building screen
  cfgame/src/window.rs         applies video settings, hosts overlay and first run
  cfgame/tests/scripts/*.txt   our input scripts (no game content)
  render/src/lib.rs            viewport(), internal scale incl. match-window, filter override
  render/src/text.rs           glyph table, font atlas, replacement of glyph draws
  render/glyphs.toml           texture hash + texel origin -> character (authored)
  render/fonts/<font>.ttf, OFL.txt
```

---

### Task 1: Controllers answer every frame

**Files:** Modify `crates/n64rt/src/bus.rs` (`si_write`, offset `0x04`); Test `crates/n64rt/tests/hw.rs`, `crates/n64rt/tests/rom.rs`.

**Interfaces:** Produces: an SI read DMA (PIF RAM → RDRAM, register offset `0x04`) first runs the joybus commands in PIF RAM (`Pif::run`), then copies, so a command block written once is answered afresh on every read with the current `pif.pads`. The write DMA still runs them too.

- [ ] **Step 1: Failing tests.** hw.rs `a_command_block_written_once_is_answered_on_every_read`: write a read-controller block for port 0 by SI write DMA, read it back with pads A held → bytes show `A`; set pads to Start, read again without writing → bytes show `START`. rom.rs `a_start_press_reaches_the_game`: two machines from power-on, one with Start held over frames 1000–1003, run to frame 1100; their `state_hash` differs after frame 1003 and the pressed one's controller-read RDRAM buffer contains `0x1000` at least once.
- [ ] **Step 2: Run, see both fail** (second read still shows A; hashes equal).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` and the ignored ROM tests of `n64rt`, `cfjit` and `cfgame` (`--test-threads 1`). The menu scripts now really navigate (into fights), so engine agreement, verify mode, late-compile share and speed now cover gameplay: all must pass; if a threshold moves (late blocks above 10%, speed), ledger the measured value and why before changing it.
- [ ] **Step 5: Commit** `fix(cfrecomp): the PIF answers controller reads every frame`.

### Task 2: Scripted sessions

**Files:** Create `crates/cfgame/src/script.rs`, `crates/cfgame/tests/scripts/{attract,vs_match,arcade,options}.txt`, `crates/cfgame/tests/sessions.rs`; Modify `crates/cfgame/src/main.rs` (`--script`, `--shots <dir>`), README.

**Interfaces:** Produces:
- `pub struct Script { .. }`; `Script::parse(text: &str) -> Result<Script, String>` (errors name the line); `Script::pads(&self, frame: u64) -> [PadState; 4]`; `Script::checkpoints(&self) -> &[(u64, String)]`; `Script::length(&self) -> u64`.
- Format, one item per line, `#` comments: `<from>-<to> p<1..4> <BUTTON>...` holds buttons (`A B Z START L R DU DD DL DR CU CD CL CR`, stick as `X<n>`/`Y<n>`, -80..80); `checkpoint <frame> <name>`; `end <frame>`. Ports named in a script are plugged in.
- `cfgame --headless --script <file> --shots <dir>` writes `<dir>/<name>.png` at each checkpoint and the usual summary.

- [ ] **Step 1: Failing tests.** script.rs unit tests: `parses_holds_checkpoints_and_end`, `overlapping_holds_combine`, `bad_line_names_its_number` (`"10-5 p1 A"` → error mentioning line 1). sessions.rs (ignored, CF_ROM) `every_session_plays_clean`: for each script, run recompiled with `Jit::chained()` + precompile, and at every checkpoint assert `cpu.unimplemented == 0`, `bus.unmapped == 0`, the VI origin changed within the last 10 frames (the picture is alive), audio RMS over the last second > 100 except where the checkpoint name ends in `_quiet`, and `state_hash` equal to an interpreter run at the first two checkpoints of each script. Plus `long_attract_stays_flat`: 20,000 frames of `attract.txt` (it loops), resident memory growth < 32 MB and the last 1000 frames no slower than the first 1000 by more than 10%.
- [ ] **Step 2: Run, see them fail** (no `Script`).
- [ ] **Step 3: Implement the parser and `--script`.** Then author the four scripts by running headless and looking at the screenshots: `attract` (no input, a full attract loop with checkpoints on each scene), `vs_match` (VS mode, two players, P1 attacks until P2 is beaten in every round, result screen, back to character select), `arcade` (Game Start, first fight played to its end either way, continue screen), `options` (every options page and back). Screenshots go in `out/` (git-ignored) only.
- [ ] **Step 4: Run** the unit tests and `CF_ROM=... cargo test --release -p cfgame --test sessions -- --ignored` → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): scripted sessions through every part of the game`.

### Task 3: Drawing faults found by the sessions

**Files:** Modify `crates/rsp_gfx/src/*.rs` and/or `crates/render/src/*.rs` as the faults require; Test `crates/rsp_gfx/tests/gfx.rs`, `crates/render/tests/render.rs`.

**Interfaces:** Consumes Task 2's checkpoint screenshots at 2x. Produces: a fault list in the ledger, one line per fault (`script/checkpoint: what is wrong`), starting with the two from recon (clapperboard's black middle, dark polygon on the story screen).

- [ ] **Step 1: Survey** every checkpoint screenshot of the four scripts and write the fault list. For each fault find the display-list commands behind it (`CF_LOG_SP`, `CF_LOG_TEX`, a temporary command dump in `build/`).
- [ ] **Step 2: Per fault, a failing unit test** that builds the same command pattern synthetically (our own words and texels, never the game's) and asserts the correct draw output (draw-list contents in rsp_gfx, or pixels from `render_offscreen` in render). Run it, see it fail.
- [ ] **Step 3: Fix** each fault until its test passes.
- [ ] **Step 4: Run** `cargo test --workspace` and `every_session_plays_clean`; regenerate the screenshots and confirm each fault is gone. A fault that cannot be fixed in this task gets a `Ruling:` line with a screenshot path for the user.
- [ ] **Step 5: Commit** `fix(cfrecomp): <the faults>` (one commit, all faults listed in the message).

### Task 4: Settings file

**Files:** Create `crates/cfgame/src/settings.rs`; Modify `crates/cfgame/Cargo.toml` (serde, toml), `crates/cfgame/src/lib.rs`; Test `crates/cfgame/tests/settings.rs`.

**Interfaces:** Produces (all `#[serde(default)]`, `Clone, Debug, PartialEq`):
- `Settings { rom: Option<PathBuf>, video: Video, audio: Audio, controls: Controls, text: Text }`
- `Video { scale: Scale, aspect: Aspect, filter: Filter, vsync: bool, window: WindowMode }`; `enum Scale { Fixed(u32), MatchWindow }` (default `Fixed(2)`, valid 1..=8); `enum Aspect { Bars, Stretch }`; `enum Filter { Game, Sharp, Smooth }` (default `Game`: the game's own per-texture choice); `enum WindowMode { Windowed, Borderless, Fullscreen }`.
- `Audio { volume: u8 }` (0..=100, default 80). `Text { replace: bool }` (default true). `Controls` is defined in Task 6; until then an empty struct with `#[serde(default)]`.
- `Settings::load(path: &Path) -> (Settings, Vec<String>)`: a missing file gives defaults and no notice; unreadable TOML gives defaults and one notice; out-of-range or unknown values fall back per field with a notice naming the key; unknown keys are ignored with a notice.
- `Settings::save(&self, path: &Path) -> std::io::Result<()>` (write to `<path>.tmp`, then rename).
- `pub fn settings_path() -> PathBuf`: `cfgame.toml` beside the executable.

- [ ] **Step 1: Failing tests:** `defaults_when_missing`, `round_trip`, `bad_scale_falls_back_with_notice` (`scale = { Fixed = 99 }` → `Fixed(2)` + notice containing `video.scale`), `not_toml_gives_defaults_and_one_notice`, `unknown_key_is_ignored_with_notice`, `load_never_writes` (file bytes unchanged after load).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.** Per-field fallback: deserialize to `toml::Value` first, then each section field by field.
- [ ] **Step 4: Run** `cargo test -p cfgame` → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): settings file beside the game`.

### Task 5: Video settings

**Files:** Modify `crates/render/src/lib.rs`, `crates/cfgame/src/window.rs`, `crates/cfgame/src/main.rs` (`--scale` sets a one-run override); Test `crates/render/tests/render.rs`, `crates/cfgame/tests/frontend.rs`.

**Interfaces:**
- render: `pub fn viewport(window: (u32, u32), stretch: bool) -> Option<(u32, u32, u32, u32)>` (x, y, w, h; `None` for a zero-size window; 4:3 centred unless `stretch`); `pub fn internal_scale(fixed: Option<u32>, window: (u32, u32)) -> u32` (`None` = match window: the smallest scale whose 320x240 covers the 4:3 viewport, clamped 1..=8); `Renderer::set_filter(&mut self, f: render::Filter)` with `pub enum Filter { Game, Sharp, Smooth }` (cfgame's `settings::Filter` converts into it); `Renderer::set_stretch(bool)`.
- window.rs: `fn apply_video(&mut self, v: &Video)` sets the scale (re-evaluated on resize for `MatchWindow`), stretch, filter, present mode (`Fifo` with vsync, else `Immediate` falling back to `Mailbox`/`Fifo` by surface capabilities), and window mode (`Fullscreen(Borderless(None))` for borderless; exclusive fullscreen with the monitor's current video mode).

- [ ] **Step 1: Failing tests.** render.rs: `viewport_cases` (1280x720 → (160,0,960,720); 800x1000 → (0,200,800,600); stretch → full window; 0x0, 0x720 and 1x4000 (4:3 height rounds to 0) → None), `match_window_scale` (960x720 → 3; 3840x2160 → 8 capped from 9; 100x100 → 1), `sharp_filter_overrides_a_linear_texture` (render_offscreen of a 2x2 linear-filtered texrect at 4x with `Filter::Sharp` → hard texel edges: exactly two colours along a row). frontend.rs: `present_mode_falls_back` (a pure `choose_present_mode(vsync, &[PresentMode]) -> PresentMode`).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement**, replacing present()'s inline 4:3 math with `viewport`.
- [ ] **Step 4: Run** `cargo test --workspace`; `cfgame --headless --script vs_match.txt --scale 8` renders 2560x1920 checkpoints without error.
- [ ] **Step 5: Commit** `feat(cfrecomp): resolution, aspect, filter, vsync and window mode`.

### Task 6: Controls and controllers

**Files:** Create `crates/cfgame/src/controls.rs` (mapping moves here from `input.rs`); Modify `crates/cfgame/src/settings.rs`, `crates/cfgame/src/window.rs`; Test `crates/cfgame/tests/controls.rs`.

**Interfaces:** Produces:
- `pub enum Control { Up, Down, Left, Right, A, B, Z, Start, L, R, CUp, CDown, CLeft, CRight }` (the old `Key`).
- `pub enum Input { Key(String) /* winit KeyCode name, e.g. "KeyK" */, Pad(String) /* gilrs Button name, e.g. "South" */ }`.
- `Controls { players: [PlayerControls; 2], deadzone: u8 /* percent, default 20 */ }`; `PlayerControls { keyboard: bool, pad: Option<usize>, bindings: Vec<(Control, Input)> }`. Defaults: player 1 = keyboard on, first gamepad, today's keys (arrows/WASD, K, J, Space, Enter, Q, E, I, L, U, O) and today's gamepad buttons; player 2 = keyboard off, second gamepad, the same gamepad buttons.
- `Controls::bind(&mut self, player: usize, control: Control, input: Input) -> Option<String>`: removes that input from every other control and player and returns a notice naming what it replaced; `Input::Key("Escape")` is refused (`Some("Esc always opens the menu")`, nothing changes).
- `pub struct KeySet` (the keys held now, by winit `KeyCode` name; `press(&str)`, `release(&str)`, `clear()`; replaces `KeyState`).
- `pub fn pads(controls: &Controls, keys: &KeySet, pads: &[(usize, GamepadState)]) -> ([PadState; 4], [bool; 4])` where `pads` lists connected gamepads by stable gilrs id order; ports 1 and 2 are present when a player has keyboard on or their pad connected; port 1 is always present.
- Gamepad identity: player slots keep the gilrs `GamepadId` they were given; a reconnect with the same id resumes in that slot.

- [ ] **Step 1: Failing tests:** `defaults_match_milestone_2` (every old key and button gives the old bits), `binding_replaces_and_says_so`, `escape_cannot_be_bound`, `two_players_from_two_pads`, `deadzone_zeroes_small_stick` (stick 15% with deadzone 20 → 0; 50% → scaled, max 80), `unplug_mid_fight_goes_neutral_then_resumes` (player 2 pad pressed A, then absent → neutral and port 2 not present; back with the same id → A again in port 2).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement**; `window.rs` feeds `pads()` and keeps the focus-loss release.
- [ ] **Step 4: Run** `cargo test --workspace` → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): rebindable controls for two players`.

### Task 7: Esc menu

**Files:** Create `crates/cfgame/src/overlay.rs`; Modify `crates/cfgame/Cargo.toml` (egui, egui-wgpu, egui-winit 0.32), `crates/cfgame/src/window.rs`; Test `crates/cfgame/tests/overlay.rs`.

**Interfaces:**
- `pub struct Menu { pub open: bool, page: Page, waiting_for: Option<(usize, Control)>, notice: Option<String> }`; `enum Page { Main, Video, Audio, Controls, Text }`; `pub enum MenuAction { Resume, Changed(Settings), Quit }`.
- `Menu::ui(&mut self, ctx: &egui::Context, settings: &Settings) -> Option<MenuAction>` draws the page. Main: Resume, Video, Audio, Controls, Text, Quit. Controls: per player, each control with its bindings; clicking one waits for the next key or button (`Menu::capture(&mut self, input: Input, settings: &mut Settings) -> Option<MenuAction>`), showing `Controls::bind`'s notice.
- Window: Esc toggles `open`; while open the game does not run frames (deviation 3), keys held when it opens are released, audio is silent, and the last game frame stays on screen under the menu. Every `Changed` is applied at once (Task 5's `apply_video`, volume, controls, text) and saved.
- Settings notices from `Settings::load` show in the menu's footer on the first open.

- [ ] **Step 1: Failing tests** (egui headless: `egui::Context::default()`, run `ctx.run` with synthetic input events, no window): `esc_menu_lists_the_pages`, `changing_scale_emits_changed_settings`, `rebinding_waits_for_input_and_reports_replacement`, `capture_of_escape_is_refused`.
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement** the menu and its hosting in `window.rs` (egui-winit for events, egui-wgpu to draw over the presented frame).
- [ ] **Step 4: Run** `cargo test --workspace` → pass; `cargo build --release -p cfgame` with no warnings.
- [ ] **Step 5: Commit** `feat(cfrecomp): Esc menu for settings and controls`.

### Task 8: Sharp text

**Files:** Create `crates/render/src/text.rs`, `crates/render/glyphs.toml`, `crates/render/fonts/<font>.ttf` + `OFL.txt`; Modify `crates/render/src/lib.rs`, `crates/render/Cargo.toml` (fontdue, serde, toml), `crates/cfgame/src/main.rs` (`--dump-glyphs <dir>`); Test `crates/render/tests/text.rs`, `crates/cfgame/tests/sessions.rs`.

**Interfaces:**
- glyphs.toml: `[[glyph]] texture = "<16 hex digits of TextureRef.key>"`, `s = <texel x>`, `t = <texel y>`, `w`, `h` (texel box of the glyph inside that texture), `char = "A"`. A glyph drawn from its own texture has `s = 0, t = 0`.
- `pub struct GlyphTable`; `GlyphTable::parse(text: &str) -> Result<GlyphTable, String>`; `GlyphTable::lookup(&self, key: u64, s: f32, t: f32) -> Option<&Glyph>` (`Glyph { ch: char, w: u32, h: u32 }`).
- `pub struct TextRenderer` holds the fontdue font and an atlas per output pixel size; the renderer, for each `TexRect` (and screen-aligned two-triangle quad) whose texture and texel origin are in the table and while `Renderer::set_text_replacement(true)`, draws the character instead: rasterised at the output size of the glyph's screen box, scaled to fill the box's height, centred in its width, coloured by the draw's combined primitive/env colour and the original glyph's average opaque colour, alpha from the font's coverage. Anything not in the table draws as today.
- `cfgame --headless --script <file> --dump-glyphs <dir>` writes every distinct texture drawn by texrect or screen-aligned quad at checkpoints, as `<key>.png` plus `index.txt` (key, size, draw counts, the screen boxes used), into `build/` only.
- Font: an OFL font chosen by side-by-side screenshots against the game's lettering (the spec leaves the choice to the builder; ledger it). Licence file beside it.

- [ ] **Step 1: Failing tests.** text.rs: `table_parses_and_looks_up` (by key and texel origin; a near origin within 0.5 texel matches; another key misses), `replaced_glyph_is_sharp_at_8x` (a synthetic 8x8 font texture of our own drawing an `A`, in a table; render_offscreen at 8x with replacement on → the glyph box has more than 16 distinct alpha-edge transitions per row where the bitmap would give at most 2), `unknown_glyph_draws_the_bitmap`, `replacement_off_draws_the_bitmap`. sessions.rs (ignored) `game_text_is_replaced`: at `options` checkpoints with replacement on, the renderer reports at least 20 replaced glyph draws and the share of glyph-texture draws missing from the table is 0.
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement** the table, atlas and replacement; then dump the game's glyph textures from all four scripts, look at them, and author `glyphs.toml` for every font texture the game uses for words (menus, character bios, story text, HUD text). Picture-only art (logos, the clay-lettered titles drawn as whole pictures) is not text and stays.
- [ ] **Step 4: Run** `cargo test --workspace` and `game_text_is_replaced`; compare checkpoints with replacement on and off at 4x (in `out/`) and fix placement until the text sits where the original did.
- [ ] **Step 5: Commit** `feat(cfrecomp): game text redrawn sharp from a vector font`.

### Task 9: First run

**Files:** Create `crates/cfgame/src/firstrun.rs`; Modify `crates/cfgame/src/main.rs` (window mode without `--rom` uses `Settings.rom`), `crates/cfgame/src/window.rs`, `crates/cfgame/Cargo.toml` (rfd); Test `crates/cfgame/tests/firstrun.rs`.

**Interfaces:**
- `pub fn check_rom(path: &Path) -> Result<Rom, String>`: plain-words messages: missing file ("That file is not there any more: <path>"), not an N64 ROM, another game ("This is <header name>, not Clay Fighter: Sculptor's Cut"), another region ("This is the <region> version; you need the USA one (NC2E)"), a bad dump (known-good hash mismatch: "This copy of the ROM is damaged or modified"). `.v64`/`.n64` byte orders are accepted (n64rom normalises).
- Start-up order in the window: `--rom` if given, else `Settings.rom`; if missing or failing `check_rom`, a first-run screen (egui) says why and offers "Choose ROM..." (rfd dialog filtered to `.z64 .v64 .n64`); a good choice is saved to `Settings.rom`. Then a "Building..." screen while `Jit::precompile` runs on a worker thread, then the game.
- `--headless` keeps requiring `--rom`.

- [ ] **Step 1: Failing tests** with synthetic ROM files in a temp dir (built from `n64rom` test helpers, no game bytes): `missing_rom_says_so`, `other_game_is_named`, `pal_region_is_named`, `byte_swapped_copy_is_accepted` (a `.v64` of a synthetic image that passes the same checks as its `.z64`), `damaged_copy_is_called_damaged`.
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement** `check_rom` (on `Rom::check_clay_fighter` and `is_known_good`), the first-run and building screens, and saving the path.
- [ ] **Step 4: Run** `cargo test --workspace` → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): first run asks for the ROM and checks it`.

### Task 10: Milestone check, README, play-test

**Files:** Create `crates/cfgame/tests/milestone3.rs`; Modify README.

- [ ] **Step 1: Failing test** `milestone3_plays_clean_and_sharp` (ignored, CF_ROM): all four scripts at 4x rendering with text replacement: `every_session_plays_clean`'s checks hold, `game_text_is_replaced` holds, and the best of three 600-frame `vs_match` runs with 4x rendering is ≥ 60 fps. Run before the README change; it must already pass (it gathers Tasks 1–9), so its red check is a planted fault: comment out Task 1's PIF run on read and see it fail, then restore.
- [ ] **Step 2: README:** status, first run, the Esc menu, settings file, controls, `--script`, the deviations above.
- [ ] **Step 3: Run** `cargo test --workspace`, then every ignored ROM test of `n64rt`, `cfjit`, `cfgame` with `--test-threads 1` → all pass.
- [ ] **Step 4: Commit** `feat(cfrecomp): milestone 3, runs nice and clean`.
- [ ] **Step 5: Hand-off:** ask the user to play in the window: arcade mode to the credits, a two-player VS match, every Esc menu page, and the first run (by renaming `cfgame.toml`). Their findings decide whether milestone 3 is done.
