//! The game window: winit + a wgpu surface, keyboard and gamepads, sound,
//! and frame pacing at 60 Hz against the real clock.

use crate::audio::AudioOut;
use crate::controls::{pads, GamepadState, Input, KeySet, MENU_KEY};
use crate::overlay::{Menu, MenuAction};
use crate::settings::{Aspect, Settings, Video, WindowMode};
use crate::firstrun::{building_ui, check_rom, first_run_ui, pick_rom};
use n64rt::{Executor, Interp, Machine};
use n64types::ViSnapshot;
use std::path::PathBuf;
use render::Renderer;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::{Fullscreen, Window, WindowId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceAction {
    Skip,
    Draw,
}

/// A minimised (zero-size) window is not drawn or reconfigured.
pub fn surface_action(w: u32, h: u32) -> SurfaceAction {
    if w == 0 || h == 0 {
        SurfaceAction::Skip
    } else {
        SurfaceAction::Draw
    }
}

const FRAME: Duration = Duration::from_nanos(16_683_333); // 59.94 Hz

/// Which engine plays the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Recompiled,
    Interpreter,
    Verify,
}

pub struct Options {
    /// The ROM to play (`--rom`, else the one remembered); none or a bad one
    /// shows the first-run screen.
    pub rom: Option<PathBuf>,
    pub engine: Engine,
    pub settings: Settings,
    /// Where changed settings are saved.
    pub settings_path: PathBuf,
    /// What loading the settings file had to say, for the menu.
    pub notices: Vec<String>,
    /// `--scale`: this run only, over the settings file.
    pub scale_override: Option<u32>,
}

/// Fifo (always supported) with vsync; without it the lowest-latency mode
/// the surface offers.
pub fn choose_present_mode(vsync: bool, modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    use wgpu::PresentMode::*;
    if vsync {
        return Fifo;
    }
    [Immediate, Mailbox].into_iter().find(|m| modes.contains(m)).unwrap_or(Fifo)
}

/// Every gilrs button, so a binding can name any of them.
const PAD_BUTTONS: [gilrs::Button; 19] = {
    use gilrs::Button::*;
    [
        South, East, North, West, C, Z, LeftTrigger, LeftTrigger2, RightTrigger, RightTrigger2, Select, Start, Mode, LeftThumb,
        RightThumb, DPadUp, DPadDown, DPadLeft, DPadRight,
    ]
};

/// The newest SDL controller database (zlib licence), added to the one
/// gilrs carries, so more pads have a known layout.
const CONTROLLER_DB: &str = include_str!("../controllers/gamecontrollerdb.txt");

/// A button's name for bindings: its gilrs name, or "Raw<n>" for one gilrs
/// cannot name (a pad without a known layout plays by button number).
fn button_name(b: gilrs::Button, code: gilrs::ev::Code) -> String {
    if b == gilrs::Button::Unknown {
        format!("Raw{}", code.into_u32())
    } else {
        format!("{b:?}")
    }
}

fn gamepad_state(g: &gilrs::Gamepad) -> GamepadState {
    use gilrs::Axis;
    let mut pressed: Vec<String> = PAD_BUTTONS.iter().filter(|b| g.is_pressed(**b)).map(|b| format!("{b:?}")).collect();
    let named: Vec<gilrs::ev::Code> = PAD_BUTTONS.iter().filter_map(|b| g.button_code(*b)).collect();
    for (code, data) in g.state().buttons() {
        if data.is_pressed() && !named.contains(&code) {
            pressed.push(format!("Raw{}", code.into_u32()));
        }
    }
    let mut left = (g.value(Axis::LeftStickX), g.value(Axis::LeftStickY));
    if g.mapping_source() == gilrs::MappingSource::None {
        // No known layout: the first two axes are the stick (y down on such pads).
        let mut axes: Vec<(u32, f32)> = g.state().axes().map(|(c, d)| (c.into_u32(), d.value())).collect();
        axes.sort_by_key(|(c, _)| *c);
        if let [(_, x), (_, y), ..] = axes[..] {
            left = (x, -y);
        }
    }
    GamepadState { pressed, left, right: (g.value(Axis::RightStickX), g.value(Axis::RightStickY)) }
}

struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    present_modes: Vec<wgpu::PresentMode>,
    renderer: Renderer,
    egui: egui_wgpu::Renderer,
}

/// Where the window is: asking for a ROM, compiling it, or playing.
enum Stage {
    NeedRom { problem: Option<String> },
    Building { machine: Machine, jit: Box<cfjit::Jit>, job: cfjit::Precompile },
    Playing { machine: Machine, exec: Box<dyn Executor> },
}

/// What egui draws this frame.
enum Ui {
    None,
    Menu,
    FirstRun(Option<String>),
    Building(usize, usize),
}

/// Compile in slices of about this long, so the building screen keeps drawing.
const BUILD_SLICE: Duration = Duration::from_millis(12);

struct App {
    stage: Stage,
    engine: Engine,
    /// `--rom`: played this run instead of the remembered ROM, not saved.
    rom_arg: Option<PathBuf>,
    settings: Settings,
    scale_override: Option<u32>,
    window: Option<Arc<Window>>,
    gpu: Option<Gpu>,
    keys: KeySet,
    /// The keys held, kept while the menu is open too: for the controls
    /// page's readout only (the game gets `keys`).
    held: KeySet,
    gilrs: Option<gilrs::Gilrs>,
    /// Which gamepads' sticks have been seen at rest.
    rest: crate::controls::StickRest,
    /// The gamepads last listed on the console.
    seen_pads: Vec<String>,
    audio: AudioOut,
    next_frame: Instant,
    error: Option<String>,
    settings_path: PathBuf,
    menu: Menu,
    egui_ctx: egui::Context,
    /// Each player's fighter in the fight now (for the move list bars).
    fighters: [Option<u8>; 2],
    /// Whether each player's gamepad is connected (the bars name its buttons).
    bar_pads: [bool; 2],
    bar_cache: [crate::moves::BarCache; 2],
    /// Keys for egui from a controller moving through the menu.
    menu_events: Vec<egui::Event>,
    /// Online play: hosting, joining, the running session, its end.
    lobby: crate::lobby::Lobby,
    /// The machine just after power-on: online sessions start from it.
    power_on: Option<n64rt::Snapshot>,
    egui_state: Option<egui_winit::State>,
    /// The last game frame's picture, shown under the menu.
    last: Option<(ViSnapshot, Vec<u8>)>,
    quit: bool,
}

impl App {
    fn make_gpu(&self, window: Arc<Window>) -> Result<Gpu, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("no GPU device: {e}"))?;
        let caps = surface.get_capabilities(&adapter);
        let present_modes = caps.present_modes.clone();
        // A non-sRGB format: the game's colors are already display values.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: choose_present_mode(self.settings.video.vsync, &present_modes),
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        if surface_action(size.width, size.height) == SurfaceAction::Draw {
            surface.configure(&device, &config);
        }
        let renderer = Renderer::new(&device, &queue, 2);
        let egui = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        Ok(Gpu { surface, device, queue, config, present_modes, renderer, egui })
    }

    /// The internal scale for the current window size.
    fn scale_now(&self, size: (u32, u32)) -> u32 {
        render::internal_scale(self.scale_override.or(self.settings.video.scale.fixed()), size)
    }

    /// Applies video settings at once: scale, aspect, filter, present mode
    /// and window mode.
    fn apply_video(&mut self, v: &Video) {
        self.settings.video = v.clone();
        if let Some(window) = &self.window {
            let want = match v.window {
                WindowMode::Windowed => None,
                WindowMode::Borderless => Some(Fullscreen::Borderless(None)),
                WindowMode::Fullscreen => {
                    let monitor = window.current_monitor();
                    let mode = monitor.as_ref().and_then(|m| {
                        let size = m.size();
                        let rate = m.refresh_rate_millihertz();
                        m.video_modes()
                            .filter(|vm| vm.size() == size)
                            .max_by_key(|vm| (Some(vm.refresh_rate_millihertz()) == rate, vm.bit_depth(), vm.refresh_rate_millihertz()))
                    });
                    Some(match mode {
                        Some(vm) => Fullscreen::Exclusive(vm),
                        None => Fullscreen::Borderless(None),
                    })
                }
            };
            if window.fullscreen() != want {
                window.set_fullscreen(want);
            }
        }
        let size = self.gpu.as_ref().map(|g| (g.config.width, g.config.height)).unwrap_or((0, 0));
        let scale = self.scale_now(size);
        let Some(gpu) = self.gpu.as_mut() else { return };
        gpu.renderer.set_scale(scale);
        gpu.renderer.set_stretch(v.aspect == Aspect::Stretch);
        gpu.renderer.set_aspect(if v.aspect == Aspect::Wide { render::Aspect::Wide } else { render::Aspect::Native });
        gpu.renderer.set_filter(v.filter.into());
        gpu.renderer.set_text_replacement(self.settings.text.replace);
        let mode = choose_present_mode(v.vsync, &gpu.present_modes);
        if gpu.config.present_mode != mode {
            gpu.config.present_mode = mode;
            if surface_action(gpu.config.width, gpu.config.height) == SurfaceAction::Draw {
                gpu.surface.configure(&gpu.device, &gpu.config);
            }
        }
    }

    /// The connected gamepads by gilrs id, and the buttons pressed since
    /// the last call (for rebinding). Also tells the menu their names, and
    /// gives a gamepad back to its player when it returns under a new id.
    fn gamepads(&mut self) -> (Vec<(usize, GamepadState)>, Vec<String>) {
        let (list, pressed, names) = self.poll_gamepads();
        self.menu.set_gamepads(names);
        let ids: Vec<usize> = list.iter().map(|(id, _)| *id).collect();
        let mut s = self.settings.clone();
        if let Some(n) = s.controls.adopt(&ids) {
            eprintln!("cfgame: {n}");
            self.apply(s);
            self.menu.say(n);
        }
        (list, pressed)
    }

    #[allow(clippy::type_complexity)]
    fn poll_gamepads(&mut self) -> (Vec<(usize, GamepadState)>, Vec<String>, Vec<(usize, String)>) {
        let Some(g) = self.gilrs.as_mut() else { return (Vec::new(), Vec::new(), Vec::new()) };
        let mut pressed = Vec::new();
        let infos: Vec<crate::controls::PadInfo> = g
            .gamepads()
            .filter(|(_, p)| p.is_connected())
            .map(|(id, p)| crate::controls::PadInfo {
                id: usize::from(id),
                vid: p.vendor_id(),
                pid: p.product_id(),
                mapped: p.mapping_source() != gilrs::MappingSource::None,
            })
            .collect();
        let use_ids = crate::controls::usable_pads(&infos);
        let usable = |id: usize| use_ids.contains(&id);
        let all: Vec<String> = g
            .gamepads()
            .filter(|(_, p)| p.is_connected())
            .map(|(id, p)| {
                let id = usize::from(id);
                let ids = match (p.vendor_id(), p.product_id()) {
                    (Some(v), Some(d)) => format!(" {v:04x}:{d:04x}"),
                    _ => String::new(),
                };
                let how = if !usable(id) {
                    " (skipped: a raw copy of a known pad)"
                } else if p.mapping_source() == gilrs::MappingSource::None {
                    " (layout unknown: buttons by number)"
                } else {
                    ""
                };
                format!("{} '{}'{ids}{how}", id + 1, p.name())
            })
            .collect();
        if all != self.seen_pads {
            eprintln!("cfgame: gamepads: {}", if all.is_empty() { "none".to_string() } else { all.join(", ") });
            self.seen_pads = all;
        }
        while let Some(e) = g.next_event() {
            if let gilrs::EventType::ButtonPressed(b, code) = e.event {
                if usable(usize::from(e.id)) {
                    pressed.push(button_name(b, code));
                }
            }
        }
        let mut list: Vec<_> = g.gamepads().filter(|(id, p)| p.is_connected() && usable(usize::from(*id))).map(|(id, p)| (usize::from(id), gamepad_state(&p))).collect();
        list.sort_by_key(|(id, _)| *id);
        let ids: Vec<usize> = list.iter().map(|(id, _)| *id).collect();
        self.rest.forget_missing(&ids);
        for (id, state) in &mut list {
            self.rest.filter(*id, state, self.settings.controls.deadzone);
        }
        let mut names: Vec<(usize, String)> = g
            .gamepads()
            .filter(|(id, p)| p.is_connected() && usable(usize::from(*id)))
            .map(|(id, p)| {
                let unknown = p.mapping_source() == gilrs::MappingSource::None;
                (usize::from(id), format!("{}{}", p.name(), if unknown { " (buttons by number)" } else { "" }))
            })
            .collect();
        names.sort_by_key(|(id, _)| *id);
        (list, pressed, names)
    }

    /// Applies and saves what the menu changed.
    fn apply(&mut self, s: Settings) {
        if s.video != self.settings.video {
            self.apply_video(&s.video);
        }
        self.audio.volume = s.audio.volume as f32 / 100.0;
        self.lobby.set_input_delay((!s.online.auto_delay).then_some(s.online.input_delay as usize));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.renderer.set_text_replacement(s.text.replace);
        }
        self.settings = s;
        if let Err(e) = self.settings.save(&self.settings_path) {
            self.menu.say(format!("could not save {}: {e}", self.settings_path.display()));
        }
    }

    fn act(&mut self, action: Option<MenuAction>) {
        match action {
            Some(MenuAction::Resume) => self.menu.toggle(),
            Some(MenuAction::Quit) => {
                // Tell the other player, if online; free the router's port.
                self.lobby.shutdown();
                self.quit = true;
            }
            Some(MenuAction::Changed(s)) => self.apply(s),
            Some(MenuAction::Host) => {
                if !self.playing() {
                    self.menu.say("Load your ROM first.".into());
                } else if let Err(e) = self.lobby.host() {
                    self.menu.say(e);
                }
            }
            Some(MenuAction::Join(code)) => {
                if !self.playing() {
                    self.menu.say("Load your ROM first.".into());
                } else if let Err(e) = self.lobby.join(&code) {
                    self.menu.say(e);
                }
            }
            Some(MenuAction::Rematch) => self.lobby.rematch(),
            Some(MenuAction::EnterLobby) => self.enter_lobby(),
            Some(MenuAction::LeaveLobby) => self.lobby.leave_lobby(),
            Some(MenuAction::SetName(name)) => match self.lobby.set_name(&name) {
                Ok(()) => {
                    self.lobby.set_player_name(&name);
                    let mut s = self.settings.clone();
                    s.players.name = name;
                    self.apply(s);
                }
                Err(e) => self.menu.say(e),
            },
            Some(MenuAction::Challenge(key)) => {
                if let Err(e) = self.lobby.challenge(&key) {
                    self.menu.say(e);
                }
            }
            Some(MenuAction::CancelChallenge) => self.lobby.cancel_challenge(),
            Some(MenuAction::Accept(id)) => {
                if let Err(e) = self.lobby.accept(&id) {
                    self.menu.say(e);
                }
            }
            Some(MenuAction::Decline(id)) => self.lobby.decline(&id),
            Some(MenuAction::Hide(key)) => {
                self.lobby.hide(&key);
                let mut s = self.settings.clone();
                if !s.players.hidden.contains(&key) {
                    s.players.hidden.push(key);
                }
                self.apply(s);
            }
            Some(MenuAction::Reply(code)) => {
                if let Err(e) = self.lobby.add_reply(&code) {
                    self.menu.say(e);
                }
            }
            Some(MenuAction::LeaveOnline) => self.lobby.leave(),
            None => {}
        }
    }

    /// Checks a ROM and starts building from it, or asks for another. A ROM
    /// the player chose is remembered once it passes.
    fn start(&mut self, path: PathBuf, chosen: bool) {
        let rom = match check_rom(&path) {
            Ok(r) => r,
            Err(problem) => {
                self.stage = Stage::NeedRom { problem: Some(problem) };
                return;
            }
        };
        self.lobby.cancel();
        self.lobby.leave_lobby();
        self.lobby.set_rom(rom.identity());
        self.lobby.rom_ok(rom.is_known_good());
        let mut machine = match Machine::boot(rom) {
            Ok(m) => m,
            Err(e) => {
                self.stage = Stage::NeedRom { problem: Some(format!("This ROM could not be started: {e}")) };
                return;
            }
        };
        self.power_on = Some(machine.snapshot());
        if chosen {
            self.settings.rom = Some(path);
            if let Err(e) = self.settings.save(&self.settings_path) {
                self.menu.say(format!("could not save {}: {e}", self.settings_path.display()));
            }
        }
        self.stage = match self.engine {
            Engine::Recompiled => {
                let mut jit = Box::new(cfjit::Jit::chained());
                let job = jit.precompile_start(&mut machine.bus, machine.entry);
                Stage::Building { machine, jit, job }
            }
            Engine::Interpreter => Stage::Playing { machine, exec: Box::new(Interp) },
            Engine::Verify => Stage::Playing { machine, exec: Box::new(cfjit::Verify::new()) },
        };
    }

    /// Esc: opens the menu (pausing, keys released) or closes it.
    fn toggle_menu(&mut self) {
        self.menu.toggle();
        self.keys.clear();
    }

    fn frame(&mut self) {
        let (gamepads, pressed) = self.gamepads();
        let c = &self.settings.controls;
        self.bar_pads = [0, 1].map(|p| c.players[p].pad.is_some_and(|id| gamepads.iter().any(|(g, _)| *g == id)));
        if !matches!(self.stage, Stage::Playing { .. }) {
            self.fighters = [None; 2];
        }
        self.menu.set_live([0, 1].map(|p| crate::controls::live_input(c, &self.held, &gamepads, p)));
        match &mut self.stage {
            Stage::NeedRom { problem } => {
                let ui = Ui::FirstRun(problem.clone());
                if self.draw(None, ui) {
                    if let Some(path) = pick_rom() {
                        self.start(path, true);
                    }
                }
                return;
            }
            Stage::Building { machine, jit, job } => {
                let started = Instant::now();
                let mut done = false;
                while !done && started.elapsed() < BUILD_SLICE {
                    done = jit.precompile_some(&mut machine.bus, job, 256);
                }
                let ui = Ui::Building(job.done(), job.total());
                if done {
                    if let Stage::Building { machine, jit, .. } = std::mem::replace(&mut self.stage, Stage::NeedRom { problem: None }) {
                        self.stage = Stage::Playing { machine, exec: jit };
                    }
                }
                self.draw(None, ui);
                return;
            }
            Stage::Playing { .. } => {}
        }
        self.controller_menu(&pressed);
        if self.menu.open && self.menu.waiting_for().is_some() {
            // A gamepad button can rebind.
            if let Some(b) = pressed.into_iter().next() {
                let mut s = self.settings.clone();
                let a = self.menu.capture(Input::Pad(b), &mut s);
                self.act(a);
            }
        }
        if self.lobby.poll().is_some() {
            // A session started: both games begin again from power-on.
            if let (Stage::Playing { machine, .. }, Some(p)) = (&mut self.stage, &self.power_on) {
                machine.restore(p);
            }
            if self.menu.open {
                self.menu.toggle();
            }
            self.keys.clear();
        }
        self.menu.set_online(self.lobby.view());
        if self.lobby.playing() {
            self.online_frame(&gamepads);
            return;
        }
        if self.menu.open {
            // Paused offline: no game frames, no sound.
            self.draw(None, Ui::Menu);
            return;
        }
        let Stage::Playing { machine, exec } = &mut self.stage else { return };
        let (pads, present) = pads(&self.settings.controls, &self.keys, &gamepads);
        machine.bus.pif.present = present;
        if self.settings.game.unlock_all {
            crate::game::apply(&mut machine.bus.rdram, &crate::game::UNLOCK_ALL);
        }
        let out = machine.run_frame_with(pads, exec.as_mut());
        self.fighters = crate::moves::fighters_now(&machine.bus.rdram);
        self.audio.push(&out.samples, out.sample_rate);
        self.draw(Some(&out), Ui::None);
        self.last = Some((out.vi, out.fb));
    }

    /// Joins the Players list: makes this player's key the first time, and
    /// connects to the relays in the background.
    fn enter_lobby(&mut self) {
        if self.lobby.in_lobby() || !self.playing() {
            return;
        }
        if !self.lobby.lobby_allowed() {
            // Said once on the Online page; nothing is connected.
            self.menu.say("The player list needs the standard USA ROM of Clay Fighter: Sculptor's Cut. Playing a friend with a code still works.".into());
            return;
        }
        let mut s = self.settings.clone();
        let keys = match netplay::nostr::Keys::from_secret_hex(&s.players.key) {
            Ok(k) => k,
            Err(_) => {
                let k = netplay::nostr::Keys::generate();
                s.players.key = k.secret_hex();
                k
            }
        };
        let urls: Vec<String> = if s.players.relays.is_empty() {
            netplay::nostr::RELAYS.iter().map(|r| r.to_string()).collect()
        } else {
            s.players.relays.clone()
        };
        let mut net = netplay::nostr::LobbyNet::new(keys, env!("CFGAME_BUILD").into(), netplay::nostr::Pool::connect(&urls));
        if !s.players.name.is_empty() {
            let _ = net.set_name(&s.players.name);
        }
        net.set_hidden(s.players.hidden.clone());
        if let Err(e) = self.lobby.enter_lobby(net) {
            self.menu.say(e);
        }
        if s != self.settings {
            self.apply(s);
        }
    }

    /// A controller in the menu: Back / View / Select or the guide button
    /// opens and closes it (unless bound to a game control), and while it
    /// is open the d-pad moves (Tab), A chooses (Space), B goes back.
    fn controller_menu(&mut self, pressed: &[String]) {
        use crate::controls::MenuKey;
        if self.menu.waiting_for().is_some() {
            return; // a button press is being bound
        }
        let bound_pads: Vec<Input> = self.settings.controls.players.iter().flat_map(|p| p.bindings.iter().map(|(_, i)| i.clone())).collect();
        let bound = |name: &str| bound_pads.contains(&Input::Pad(name.into()));
        for name in pressed {
            let Some(&k) = crate::controls::menu_keys(std::slice::from_ref(name)).first() else { continue };
            if k == MenuKey::Toggle {
                if !bound(name) {
                    self.toggle_menu();
                }
                continue;
            }
            if !self.menu.open {
                continue;
            }
            let key = |key, shift: bool| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE },
            };
            match k {
                MenuKey::Down => self.menu_events.push(key(egui::Key::Tab, false)),
                MenuKey::Up => self.menu_events.push(key(egui::Key::Tab, true)),
                MenuKey::Left => self.menu_events.push(key(egui::Key::ArrowLeft, false)),
                MenuKey::Right => self.menu_events.push(key(egui::Key::ArrowRight, false)),
                MenuKey::Choose => self.menu_events.push(key(egui::Key::Space, false)),
                MenuKey::Back => {
                    if !self.menu.back() {
                        self.toggle_menu();
                    }
                }
                MenuKey::Toggle => {}
            }
        }
    }

    /// Runs a frame if one is due, keeping the 59.94 Hz pace.
    fn frame_if_due(&mut self) {
        let now = Instant::now();
        if now >= self.next_frame {
            self.frame();
            // Never try to catch up more than a few frames.
            self.next_frame = (self.next_frame + FRAME).max(now - FRAME * 3);
        }
    }

    /// One online frame: never paused (the menu over it sends no input),
    /// this player's controller as player 1's controls say, whatever side
    /// they play.
    fn online_frame(&mut self, gamepads: &[(usize, GamepadState)]) {
        let local: crate::online::NetPad =
            if self.menu.open { Default::default() } else { pads(&self.settings.controls, &self.keys, gamepads).0[0].into() };
        let Stage::Playing { machine, exec } = &mut self.stage else { return };
        let Some(session) = self.lobby.session() else { return };
        let t = session.tick(local, machine, exec.as_mut());
        if t.out.is_some() {
            self.fighters = crate::moves::fighters_now(&machine.bus.rdram);
        }
        if let Some(end) = t.ended {
            eprintln!("cfgame: {}", end.message());
            self.lobby.end(end);
            self.menu.set_online(self.lobby.view());
            self.menu.show_online();
        }
        let ui = if self.menu.open { Ui::Menu } else { Ui::None };
        match t.out {
            Some(out) => {
                self.audio.push(&out.samples, out.sample_rate);
                self.draw(Some(&out), ui);
                self.last = Some((out.vi, out.fb));
            }
            None => {
                self.draw(None, ui);
            }
        }
    }

    /// Presents a new game frame, or the last one, with `ui` drawn over it.
    /// True when the first-run screen's Choose ROM button was pressed.
    fn draw(&mut self, out: Option<&n64rt::FrameOut>, ui: Ui) -> bool {
        let mut choose = false;
        let Some(gpu) = self.gpu.as_mut() else { return false };
        let (w, h) = (gpu.config.width, gpu.config.height);
        if surface_action(w, h) == SurfaceAction::Skip {
            return false;
        }
        let tex = match gpu.surface.get_current_texture() {
            Ok(t) => t,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return false;
            }
            Err(_) => return false,
        };
        let view = tex.texture.create_view(&Default::default());
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        // The fight HUD stays where the game put it, in the 4:3 middle, with
        // or without move lists: render::Hud::Edges moves it out to the
        // corners, but it falls back to the middle whenever a combo banner
        // touches the HUD, so the HUD would jump about.
        gpu.renderer.set_hud(render::Hud::Centre);
        match (out, &self.last) {
            (Some(o), _) => gpu.renderer.draw_frame(&o.draws, &o.vi, &o.fb, &mut enc, &view, gpu.config.format, (w, h)),
            (None, Some((vi, fb))) => gpu.renderer.draw_frame(&[], vi, fb, &mut enc, &view, gpu.config.format, (w, h)),
            (None, None) => {
                let _ = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
            }
        }
        let mut action = None;
        let bars = if self.settings.game.move_lists && self.fighters.iter().any(Option::is_some) {
            match self.settings.video.aspect {
                Aspect::Wide => crate::moves::wide_panels((w, h)),
                a => crate::moves::bars((w, h), a == Aspect::Stretch),
            }
        } else {
            None
        };
        let notice = if self.menu.open { None } else { self.lobby.notice() };
        let show = !matches!(ui, Ui::None) || bars.is_some() || notice.is_some();
        if let (true, Some(state), Some(window)) = (show, self.egui_state.as_mut(), self.window.as_ref()) {
            // Larger windows get a larger menu.
            let ppp = window.scale_factor() as f32;
            self.egui_ctx.set_zoom_factor((h as f32 / ppp / 600.0).clamp(1.0, 3.0));
            let mut raw = state.take_egui_input(window);
            // A controller's moves in the menu, as keys egui understands.
            raw.events.append(&mut self.menu_events);
            let settings = &self.settings;
            let menu = &mut self.menu;
            let (fighters, bar_pads, cache) = (self.fighters, self.bar_pads, &mut self.bar_cache);
            let wide = self.settings.video.aspect == Aspect::Wide;
            // Who plays each side: online, the players' names (and which is
            // this one); offline, the controller ports.
            let whos: [String; 2] = match self.lobby.session() {
                Some(s) => {
                    let (names, me) = (s.names(), s.role().player());
                    [0, 1].map(|p| format!("P{} {}{}", p + 1, names[p], if p == me { " (you)" } else { "" }))
                }
                None => ["Player 1".into(), "Player 2".into()],
            };
            let full = self.egui_ctx.run(raw, |ctx| {
                if let Some(text) = &notice {
                    // A challenge waiting: shown over the game, never taking input.
                    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("challenge notice")));
                    let font = egui::FontId::proportional(16.0);
                    let galley = ctx.fonts(|f| f.layout_no_wrap(text.clone(), font, egui::Color32::from_rgb(255, 210, 90)));
                    let at = egui::pos2(ctx.screen_rect().center().x - galley.size().x / 2.0, 12.0);
                    painter.rect_filled(egui::Rect::from_min_size(at, galley.size()).expand(8.0), 6.0, egui::Color32::from_black_alpha(190));
                    painter.galley(at, galley, egui::Color32::WHITE);
                }
                if let Some(rects) = bars {
                    let ppp = ctx.pixels_per_point();
                    for p in 0..2 {
                        let (Some(f), (x, y, bw, bh)) = (fighters[p].and_then(crate::moves::fighter), rects[p]) else { continue };
                        let rect = egui::Rect::from_min_size(egui::pos2(x as f32 / ppp, y as f32 / ppp), egui::vec2(bw as f32 / ppp, bh as f32 / ppp));
                        if wide {
                            // Over the picture's extra sides (scenery only: the
                            // game keeps both fighters inside its 4:3 view).
                            crate::moves::backing(ctx, rect);
                        }
                        let buttons = crate::moves::Buttons::for_player(&settings.controls, p, bar_pads[p]);
                        crate::moves::paint(ctx, rect, f, &buttons, &whos[p], &mut cache[p]);
                    }
                }
                match &ui {
                    Ui::Menu => action = menu.ui(ctx, settings),
                    Ui::FirstRun(problem) => choose = first_run_ui(ctx, problem.as_deref()),
                    Ui::Building(done, total) => building_ui(ctx, *done, *total),
                    Ui::None => {}
                }
            });
            state.handle_platform_output(window, full.platform_output);
            let jobs = self.egui_ctx.tessellate(full.shapes, full.pixels_per_point);
            let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: full.pixels_per_point };
            for (id, delta) in &full.textures_delta.set {
                gpu.egui.update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
            let cmds = gpu.egui.update_buffers(&gpu.device, &gpu.queue, &mut enc, &jobs, &screen);
            {
                let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("menu"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                gpu.egui.render(&mut pass.forget_lifetime(), &jobs, &screen);
            }
            for id in &full.textures_delta.free {
                gpu.egui.free_texture(id);
            }
            gpu.queue.submit(cmds.into_iter().chain([enc.finish()]));
        } else {
            gpu.queue.submit([enc.finish()]);
        }
        tex.present();
        self.act(action);
        choose
    }

    fn playing(&self) -> bool {
        matches!(self.stage, Stage::Playing { .. })
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Clay Fighter: Sculptor's Cut")
            .with_inner_size(winit::dpi::LogicalSize::new(960.0, 720.0));
        let window = match el.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(format!("could not open a window: {e}"));
                el.exit();
                return;
            }
        };
        match self.make_gpu(window.clone()) {
            Ok(g) => self.gpu = Some(g),
            Err(e) => {
                self.error = Some(e);
                el.exit();
                return;
            }
        }
        self.egui_state = Some(egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        ));
        self.window = Some(window);
        let video = self.settings.video.clone();
        self.apply_video(&video);
        if let Some(path) = self.rom_arg.clone().or_else(|| self.settings.rom.clone()) {
            self.start(path, false);
        }
        self.next_frame = Instant::now();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.menu.open || !self.playing() {
            if let (Some(state), Some(window)) = (self.egui_state.as_mut(), self.window.as_ref()) {
                let _ = state.on_window_event(window, &event);
            }
        }
        match event {
            WindowEvent::CloseRequested => {
                self.lobby.shutdown();
                el.exit();
            }
            WindowEvent::Resized(size) => {
                let scale = self.scale_now((size.width, size.height));
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.config.width = size.width;
                    gpu.config.height = size.height;
                    if surface_action(size.width, size.height) == SurfaceAction::Draw {
                        gpu.surface.configure(&gpu.device, &gpu.config);
                        gpu.renderer.set_scale(scale);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key: PhysicalKey::Code(code), state, repeat: false, .. }, .. } => {
                let name = format!("{code:?}");
                match state {
                    ElementState::Pressed => self.held.press(&name),
                    ElementState::Released => self.held.release(&name),
                }
                if !self.playing() {
                    if name == MENU_KEY && state == ElementState::Pressed {
                        self.quit = true;
                    }
                } else if self.menu.open {
                    if state == ElementState::Pressed {
                        if self.menu.waiting_for().is_some() {
                            let mut s = self.settings.clone();
                            let a = self.menu.capture(Input::Key(name), &mut s);
                            self.act(a);
                        } else if name == MENU_KEY {
                            self.toggle_menu();
                        }
                    }
                } else if name == MENU_KEY {
                    if state == ElementState::Pressed {
                        self.toggle_menu();
                    }
                } else {
                    match state {
                        ElementState::Pressed => self.keys.press(&name),
                        ElementState::Released => self.keys.release(&name),
                    }
                }
            }
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.held.clear();
            }
            WindowEvent::RedrawRequested => self.frame_if_due(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.quit {
            el.exit();
            return;
        }
        if self.window.is_some() {
            let minimised = self.window.as_ref().and_then(|w| w.is_minimized()).unwrap_or(false);
            if Instant::now() >= self.next_frame {
                if self.lobby.playing() || (minimised && self.lobby.in_lobby()) {
                    // Online the game never waits on a redraw: Windows sends
                    // none to a minimised window, which would stop the match
                    // for both players (a pause by other means).
                    self.frame_if_due();
                } else if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
        }
    }
}

/// Runs the game in a window until it is closed.
pub fn run(opts: Options) -> Result<(), String> {
    let el = EventLoop::new().map_err(|e| e.to_string())?;
    let lobby = crate::lobby::Lobby::new(
        netplay::Hello { protocol: netplay::PROTOCOL, build: env!("CFGAME_BUILD").into(), rom: [0; 32], key: 0, name: opts.settings.players.name.clone() },
        (!opts.settings.online.auto_delay).then_some(opts.settings.online.input_delay as usize),
        opts.settings_path.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
    );
    let mut app = App {
        rom_arg: opts.rom,
        stage: Stage::NeedRom { problem: None },
        engine: opts.engine,
        audio: {
            let mut a = AudioOut::new();
            a.volume = opts.settings.audio.volume as f32 / 100.0;
            a
        },
        settings: opts.settings,
        scale_override: opts.scale_override,
        settings_path: opts.settings_path,
        menu: Menu::new(opts.notices),
        egui_ctx: {
            let ctx = egui::Context::default();
            crate::moves::install_fonts(&ctx);
            ctx
        },
        fighters: [None; 2],
        bar_pads: [false; 2],
        bar_cache: Default::default(),
        menu_events: Vec::new(),
        lobby,
        power_on: None,
        egui_state: None,
        last: None,
        quit: false,
        window: None,
        gpu: None,
        keys: KeySet::default(),
        held: KeySet::default(),
        // A checkout with CRLF line endings would end each layout with
        // "platform:Windows\r", which matches nothing: strip them.
        gilrs: gilrs::GilrsBuilder::new().add_mappings(&CONTROLLER_DB.replace('\r', "")).build().ok(),
        rest: Default::default(),
        seen_pads: Vec::new(),
        next_frame: Instant::now(),
        error: None,
    };
    el.run_app(&mut app).map_err(|e| e.to_string())?;
    let dry = app.audio.underruns();
    if dry > 0 {
        eprintln!("cfgame: the sound device ran dry {dry} times");
    }
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
