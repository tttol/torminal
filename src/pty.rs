use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;

pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    pub writer: Box<dyn Write + Send>,
    _child: Box<dyn portable_pty::Child + Send>,
}

impl PtySession {
    pub fn spawn(cols: u16, rows: u16, proxy: EventLoopProxy<UserEvent>) -> anyhow::Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;

        let mut cmd = CommandBuilder::new("zsh");
        cmd.env("TERM", "xterm-256color");

        let child = pair.slave.spawn_command(cmd)?;
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let master = pair.master;

        spawn_reader_thread(reader, proxy);

        Ok(Self { master, writer, _child: child })
    }

    pub fn write_input(&mut self, data: &[u8]) {
        let _ = self.writer.write_all(data);
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
}

fn spawn_reader_thread(mut reader: Box<dyn Read + Send>, proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if proxy.send_event(UserEvent::PtyData(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
}
