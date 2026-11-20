//! The game window: winit + a wgpu surface, keyboard and gamepads, sound,
//! and frame pacing at 60 Hz against the real clock.

use crate::audio::AudioOut;
use crate::input::{pads_from, present_from, GamepadState, Key, KeyState};
use n64rt::{Executor, Machine};
use n64types::buttons;
use render::Renderer;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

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

pub struct Options {
    pub scale: u32,
}

fn key_for(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::ArrowUp | KeyCode::KeyW => Key::Up,
        KeyCode::ArrowDown | KeyCode::KeyS => Key::Down,
        KeyCode::ArrowLeft | KeyCode::KeyA => Key::Left,
        KeyCode::ArrowRight | KeyCode::KeyD => Key::Right,
        KeyCode::KeyK => Key::A,
        KeyCode::KeyJ => Key::B,
        KeyCode::Space => Key::Z,
        KeyCode::Enter => Key::Start,
        KeyCode::KeyQ => Key::L,
        KeyCode::KeyE => Key::R,
        KeyCode::KeyI => Key::CUp,
        KeyCode::KeyL => Key::CDown,
        KeyCode::KeyU => Key::CLeft,
        KeyCode::KeyO => Key::CRight,
        _ => return None,
    })
}

fn gamepad_state(g: &gilrs::Gamepad) -> GamepadState {
    use gilrs::{Axis, Button};
    let mut b = 0u16;
    let map = [
        (Button::South, buttons::A),
        (Button::West, buttons::B),
        (Button::North, buttons::C_LEFT),
        (Button::East, buttons::C_DOWN),
        (Button::LeftTrigger2, buttons::Z),
        (Button::RightTrigger2, buttons::Z),
        (Button::LeftTrigger, buttons::L),
        (Button::RightTrigger, buttons::R),
        (Button::Start, buttons::START),
        (Button::DPadUp, buttons::D_UP),
        (Button::DPadDown, buttons::D_DOWN),
        (Button::DPadLeft, buttons::D_LEFT),
        (Button::DPadRight, buttons::D_RIGHT),
    ];
    for (button, bit) in map {
        if g.is_pressed(button) {
            b |= bit;
        }
    }
    let (rx, ry) = (g.value(Axis::RightStickX), g.value(Axis::RightStickY));
    if rx > 0.5 {
        b |= buttons::C_RIGHT;
    }
    if rx < -0.5 {
        b |= buttons::C_LEFT;
    }
    if ry > 0.5 {
        b |= buttons::C_UP;
    }
    if ry < -0.5 {
        b |= buttons::C_DOWN;
    }
    let axis = |v: f32| (v.clamp(-1.0, 1.0) * 80.0) as i8;
    GamepadState { buttons: b, x: axis(g.value(Axis::LeftStickX)), y: axis(g.value(Axis::LeftStickY)) }
}

struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

struct App {
    machine: Machine,
    exec: Box<dyn Executor>,
    scale: u32,
    window: Option<Arc<Window>>,
    gpu: Option<Gpu>,
    keys: KeyState,
    gilrs: Option<gilrs::Gilrs>,
    audio: AudioOut,
    next_frame: Instant,
    error: Option<String>,
}

impl App {
    fn make_gpu(&self, window: Arc<Window>) -> Result<Gpu, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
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
        // A non-sRGB format: the game's colors are already display values.
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
        };
        if surface_action(size.width, size.height) == SurfaceAction::Draw {
            surface.configure(&device, &config);
        }
        let renderer = Renderer::new(&device, &queue, self.scale);
        Ok(Gpu { surface, device, queue, config, renderer })
    }

    fn gamepads(&mut self) -> Vec<GamepadState> {
        let Some(g) = self.gilrs.as_mut() else { return Vec::new() };
        while g.next_event().is_some() {}
        let mut list: Vec<_> = g.gamepads().filter(|(_, p)| p.is_connected()).collect();
        list.sort_by_key(|(id, _)| usize::from(*id));
        list.iter().map(|(_, p)| gamepad_state(p)).collect()
    }

    fn frame(&mut self) {
        let pads = self.gamepads();
        self.machine.bus.pif.present = present_from(&pads);
        let out = self.machine.run_frame_with(pads_from(&self.keys, &pads), self.exec.as_mut());
        self.audio.push(&out.samples, out.sample_rate);
        let Some(gpu) = self.gpu.as_mut() else { return };
        let (w, h) = (gpu.config.width, gpu.config.height);
        if surface_action(w, h) == SurfaceAction::Skip {
            return;
        }
        let tex = match gpu.surface.get_current_texture() {
            Ok(t) => t,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(_) => return,
        };
        let view = tex.texture.create_view(&Default::default());
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        gpu.renderer.draw_frame(&out.draws, &out.vi, &out.fb, &mut enc, &view, gpu.config.format, (w, h));
        gpu.queue.submit([enc.finish()]);
        tex.present();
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
        self.window = Some(window);
        self.next_frame = Instant::now();
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.config.width = size.width;
                    gpu.config.height = size.height;
                    if surface_action(size.width, size.height) == SurfaceAction::Draw {
                        gpu.surface.configure(&gpu.device, &gpu.config);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key: PhysicalKey::Code(code), state, repeat: false, .. }, .. } => {
                if code == KeyCode::Escape && state == ElementState::Pressed {
                    el.exit();
                } else if let Some(k) = key_for(code) {
                    match state {
                        ElementState::Pressed => self.keys.press(k),
                        ElementState::Released => self.keys.release(k),
                    }
                }
            }
            WindowEvent::Focused(false) => self.keys = KeyState::default(),
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                if now >= self.next_frame {
                    self.frame();
                    // Never try to catch up more than a few frames.
                    self.next_frame = (self.next_frame + FRAME).max(now - FRAME * 3);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(w) = &self.window {
            if Instant::now() >= self.next_frame {
                w.request_redraw();
            }
            el.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
        }
    }
}

/// Runs the game in a window until it is closed.
pub fn run(machine: Machine, exec: Box<dyn Executor>, opts: Options) -> Result<(), String> {
    let el = EventLoop::new().map_err(|e| e.to_string())?;
    let mut app = App {
        machine,
        exec,
        scale: opts.scale,
        window: None,
        gpu: None,
        keys: KeyState::default(),
        gilrs: gilrs::Gilrs::new().ok(),
        audio: AudioOut::new(),
        next_frame: Instant::now(),
        error: None,
    };
    el.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
