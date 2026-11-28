// SPDX-License-Identifier: GPL-3.0-or-later
//! A running FreeRDP client process.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::gio::prelude::*;
use gtk::{gio, glib};

use crate::model::Connection;
use crate::rdp::{self, Credentials, Engine, ExitKind};

const LOG_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    WaitingUser,
    Connected,
    Ended,
}

#[derive(Debug, Clone)]
pub enum Event {
    StateChanged,
    /// FreeRDP asks whether to trust a certificate. Answer with
    /// [`Session::answer`]: "Y" (always), "T" (this time) or "N".
    Certificate { details: String, changed: bool },
    /// Gateway / server consent message, answer "Y" or "N".
    Consent { text: String },
    Exited { code: i32, kind: ExitKind, message: String },
    /// Embedded only: credentials needed mid-connection (answer_auth).
    Authenticate { gateway: bool },
    /// Embedded only: header menu actions.
    RequestSendFiles,
    RequestLog,
}

type Handler = Box<dyn Fn(&Session, Event)>;

pub struct Inner {
    pub conn: Connection,
    pub engine: Engine,
    pub transfer_dir: Option<PathBuf>,
    state: Cell<State>,
    log: RefCell<String>,
    pending: RefCell<String>,
    process: RefCell<Option<gio::Subprocess>>,
    handler: RefCell<Option<Handler>>,
    generation: Cell<u32>,
    user_stopped: Cell<bool>,
}

#[derive(Clone)]
pub struct Session(Rc<Inner>);

impl PartialEq for Session {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for Session {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Session {
    pub fn new(conn: Connection, engine: Engine, transfer_dir: Option<PathBuf>) -> Self {
        Session(Rc::new(Inner {
            conn,
            engine,
            transfer_dir,
            state: Cell::new(State::Connecting),
            log: RefCell::new(String::new()),
            pending: RefCell::new(String::new()),
            process: RefCell::new(None),
            handler: RefCell::new(None),
            generation: Cell::new(0),
            user_stopped: Cell::new(false),
        }))
    }

    pub fn connect_event<F: Fn(&Session, Event) + 'static>(&self, f: F) {
        *self.handler.borrow_mut() = Some(Box::new(f));
    }

    fn emit(&self, ev: Event) {
        if let Some(h) = self.handler.borrow().as_ref() {
            h(self, ev);
        }
    }

    pub fn state(&self) -> State {
        self.state.get()
    }

    fn set_state(&self, s: State) {
        if self.state.get() != s {
            self.state.set(s);
            self.emit(Event::StateChanged);
        }
    }

    pub fn is_running(&self) -> bool {
        self.process.borrow().is_some()
    }

    pub fn log(&self) -> String {
        self.log.borrow().clone()
    }

    fn append_log(&self, text: &str) {
        let mut log = self.log.borrow_mut();
        log.push_str(text);
        if log.len() > LOG_LIMIT {
            let mut cut = log.len() - LOG_LIMIT;
            while !log.is_char_boundary(cut) {
                cut += 1;
            }
            log.drain(..cut);
        }
    }

    /// Launch the client. Any previous process must have ended.
    pub fn start(&self, creds: &Credentials) -> Result<(), String> {
        let binary = self
            .engine
            .binary()
            .or_else(|| Engine::X11.binary())
            .ok_or_else(|| "Cliente FreeRDP não encontrado".to_string())?;

        rdp::validate(&self.conn, creds)?;

        if let Some(dir) = &self.transfer_dir {
            let _ = std::fs::create_dir_all(dir);
        }

        if !self.conn.wol_mac.trim().is_empty() {
            match send_wol(&self.conn.wol_mac) {
                Ok(()) => self.append_log("» Pacote Wake-on-LAN enviado\n"),
                Err(e) => self.append_log(&format!("» Falha no Wake-on-LAN: {e}\n")),
            }
        }

        let args = rdp::build_args(
            &self.conn,
            creds,
            self.engine,
            self.transfer_dir.as_deref(),
            crate::APP_ID,
            None,
        );
        self.append_log(&format!("» {} {}\n", binary, rdp::redact(&args)));

        // Arguments (including passwords) travel through a pipe on fd 3.
        let (reader, mut writer) = std::io::pipe().map_err(|e| e.to_string())?;
        let mut payload = String::new();
        for arg in &args {
            if arg.contains('\n') {
                return Err("Argumento contém quebra de linha".into());
            }
            payload.push_str(arg);
            payload.push('\n');
        }
        writer.write_all(payload.as_bytes()).map_err(|e| e.to_string())?;
        drop(writer);

        let launcher = gio::SubprocessLauncher::new(
            gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE,
        );
        // SAFETY: fd 3 is only used as the target number inside the child.
        launcher.take_fd(std::os::fd::OwnedFd::from(reader), unsafe { std::os::fd::BorrowedFd::borrow_raw(3) });
        if self.engine == Engine::Sdl {
            launcher.setenv("SDL_VIDEO_DRIVER", "wayland,x11", false);
        }

        let proc = launcher
            .spawn(&[std::ffi::OsStr::new(&binary), std::ffi::OsStr::new("/args-from:fd:3")])
            .map_err(|e| e.to_string())?;
        drop(launcher);

        self.generation.set(self.generation.get() + 1);
        let gen = self.generation.get();
        self.user_stopped.set(false);
        self.pending.borrow_mut().clear();
        *self.process.borrow_mut() = Some(proc.clone());
        self.set_state(State::Connecting);
        self.schedule_connected(gen);

        // Read output.
        if let Some(stdout) = proc.stdout_pipe() {
            let this = self.clone();
            glib::spawn_future_local(async move {
                loop {
                    match stdout.read_future(vec![0u8; 4096], glib::Priority::DEFAULT).await {
                        Ok((buf, n)) if n > 0 => {
                            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                            this.on_output(&text);
                        }
                        _ => break,
                    }
                }
            });
        }

        // Wait for exit.
        let this = self.clone();
        glib::spawn_future_local(async move {
            let _ = proc.wait_future().await;
            let code = if proc.has_exited() { proc.exit_status() } else { -1 };
            this.process.borrow_mut().take();
            let (mut kind, mut message) = rdp::describe_exit(code);
            if this.user_stopped.get() {
                kind = ExitKind::Normal;
                message = "Desconectado";
            }
            this.append_log(&format!("» Processo terminou com código {code}: {message}\n"));
            this.set_state(State::Ended);
            this.emit(Event::Exited { code, kind, message: message.to_string() });
        });
        Ok(())
    }

    fn schedule_connected(&self, gen: u32) {
        let this = self.clone();
        glib::timeout_add_seconds_local_once(4, move || {
            if this.generation.get() == gen && this.is_running() && this.state() == State::Connecting {
                this.set_state(State::Connected);
            }
        });
    }

    fn on_output(&self, text: &str) {
        self.append_log(text);
        let mut pending = self.pending.borrow_mut();
        pending.push_str(text);

        if let Some(pos) = pending.find("(Y/T/N)") {
            let before = pending[..pos].to_string();
            pending.clear();
            drop(pending);
            let changed = before.contains("CHANGED") || before.contains("does not match") || before.contains("MISMATCH");
            let details = clean_prompt_text(&before, "Do you trust the above certificate?");
            self.set_state(State::WaitingUser);
            self.emit(Event::Certificate { details, changed });
            return;
        }
        if let Some(pos) = pending.find("(Y/N)") {
            let before = pending[..pos].to_string();
            pending.clear();
            drop(pending);
            let text = clean_prompt_text(&before, "I understand and agree");
            self.set_state(State::WaitingUser);
            self.emit(Event::Consent { text });
            return;
        }
        // Keep the buffer bounded: only the tail can hold a partial prompt.
        if pending.len() > 16 * 1024 {
            let mut cut = pending.len() - 8 * 1024;
            while !pending.is_char_boundary(cut) {
                cut += 1;
            }
            pending.drain(..cut);
        }
    }

    /// Reply to a prompt on the client's stdin.
    pub fn answer(&self, reply: &str) {
        let proc = self.process.borrow().clone();
        if let Some(stdin) = proc.as_ref().and_then(|p| p.stdin_pipe()) {
            let bytes = glib::Bytes::from_owned(format!("{reply}\n").into_bytes());
            let _ = stdin.write_bytes(&bytes, gio::Cancellable::NONE);
            let _ = stdin.flush(gio::Cancellable::NONE);
        }
        self.set_state(State::Connecting);
        self.schedule_connected(self.generation.get());
    }

    pub fn stop(&self) {
        self.user_stopped.set(true);
        let proc = self.process.borrow().clone();
        if let Some(p) = proc {
            p.send_signal(15);
            let weak = p.downgrade();
            glib::timeout_add_seconds_local_once(3, move || {
                if let Some(p) = weak.upgrade() {
                    if !p.has_exited() {
                        p.force_exit();
                    }
                }
            });
        }
    }
}

/// Strip FreeRDP log lines and the prompt itself, keep the human text.
fn clean_prompt_text(raw: &str, prompt: &str) -> String {
    raw.lines()
        .map(str::trim_end)
        .filter(|l| !l.trim_start().starts_with('['))
        .filter(|l| !l.contains(prompt))
        .filter(|l| !(l.trim().len() > 3 && l.trim().chars().all(|c| c == '@')))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn send_wol(mac: &str) -> Result<(), String> {
    let bytes: Vec<u8> = mac
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .map(|s| u8::from_str_radix(s, 16))
        .collect::<Result<_, _>>()
        .map_err(|_| "MAC inválido".to_string())?;
    if bytes.len() != 6 {
        return Err("MAC inválido".into());
    }
    let mut packet = vec![0xFFu8; 6];
    for _ in 0..16 {
        packet.extend_from_slice(&bytes);
    }
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    for port in [9u16, 7] {
        sock.send_to(&packet, ("255.255.255.255", port)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Run `<client> /list:monitor` and parse it (blocking, very fast).
pub fn list_monitors(engine: Engine) -> Vec<rdp::RemoteMonitor> {
    let Some(bin) = engine.binary().or_else(|| Engine::X11.binary()) else {
        return Vec::new();
    };
    match std::process::Command::new(bin).arg("/list:monitor").output() {
        Ok(out) => rdp::parse_monitor_list(&String::from_utf8_lossy(&out.stdout)),
        Err(_) => Vec::new(),
    }
}
