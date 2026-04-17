mod config;
mod pty;
mod renderer;
mod terminal;

use config::Config;
use pty::PtySession;
use renderer::Renderer;
use terminal::TerminalState;

use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    terminal: TerminalState,
    pty: Option<PtySession>,
    config: Config,
    modifiers: ModifiersState,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            renderer: None,
            terminal: TerminalState::new(80, 24),
            pty: None,
            config: Config::load(),
            modifiers: ModifiersState::default(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes().with_title("torminal");
        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        let renderer = pollster::block_on(Renderer::new(window.clone(), &self.config));
        let (cols, rows) = renderer.terminal_size();
        self.terminal.resize(cols, rows);
        let pty = PtySession::spawn(cols as u16, rows as u16).expect("zsh spawn failed");
        self.renderer = Some(renderer);
        self.pty = Some(pty);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Resized(size) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(size.width, size.height);
                    let (cols, rows) = r.terminal_size();
                    self.terminal.resize(cols, rows);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(pty) = &mut self.pty {
                    if let Some(data) = key_to_bytes(&event, self.modifiers) {
                        pty.write_input(&data);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(pty) = &mut self.pty {
                    while let Some(data) = pty.try_read() {
                        self.terminal.process(&data);
                    }
                }
                if let Some(r) = &mut self.renderer {
                    r.render(&self.terminal);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

fn key_to_bytes(event: &KeyEvent, modifiers: ModifiersState) -> Option<Vec<u8>> {
    match &event.logical_key {
        Key::Named(named) => match named {
            NamedKey::Enter => Some(b"\r".to_vec()),
            NamedKey::Backspace => Some(b"\x7f".to_vec()),
            NamedKey::Escape => Some(b"\x1b".to_vec()),
            NamedKey::Tab => Some(b"\t".to_vec()),
            NamedKey::ArrowUp => Some(b"\x1b[A".to_vec()),
            NamedKey::ArrowDown => Some(b"\x1b[B".to_vec()),
            NamedKey::ArrowRight => Some(b"\x1b[C".to_vec()),
            NamedKey::ArrowLeft => Some(b"\x1b[D".to_vec()),
            NamedKey::Home => Some(b"\x1b[H".to_vec()),
            NamedKey::End => Some(b"\x1b[F".to_vec()),
            NamedKey::PageUp => Some(b"\x1b[5~".to_vec()),
            NamedKey::PageDown => Some(b"\x1b[6~".to_vec()),
            NamedKey::Delete => Some(b"\x1b[3~".to_vec()),
            _ => None,
        },
        Key::Character(s) => {
            if modifiers.control_key() {
                let byte = s.chars().next()?;
                let ctrl = (byte as u8) & 0x1f;
                return Some(vec![ctrl]);
            }
            Some(s.as_bytes().to_vec())
        }
        _ => None,
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new();
    event_loop.run_app(&mut app).unwrap();
}
