// SPDX-License-Identifier: GPL-3.0-or-later
//! RDP session rendered inside the CapivaRDP window, on top of the C bridge
//! in `csrc/capi.c` (libfreerdp).
//!
//! The RDP connection runs on its own thread. C callbacks post [`Msg`]s to
//! the GTK main loop; prompts (certificate, credentials) block the RDP
//! thread until the main thread answers.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::model::Connection;
use crate::rdp::{self, Credentials, Engine, ExitKind, Geometry};
use crate::session::{Event, State};
use crate::view::RdpView;

// ----------------------------------------------------------------------
// FFI

#[repr(C)]
struct CapSession {
    _private: [u8; 0],
}

type CbConnected = extern "C" fn(*mut c_void, u32, u32);
type CbFrame = extern "C" fn(*mut c_void, i32, i32, i32, i32);
type CbResized = extern "C" fn(*mut c_void, u32, u32);
type CbPointer = extern "C" fn(*mut c_void, *const u8, u32, u32, u32, u32);
type CbVoid = extern "C" fn(*mut c_void);
type CbCert = extern "C" fn(
    *mut c_void,
    *const c_char,
    u16,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    c_int,
) -> c_int;
type CbAuth = extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char, *mut *mut c_char) -> c_int;
type CbConsent = extern "C" fn(*mut c_void, *const c_char) -> c_int;
type CbClipFormats = extern "C" fn(*mut c_void, c_int, c_int);
type CbClipData = extern "C" fn(*mut c_void, c_int, *const u8, usize);
type CbClipReq = extern "C" fn(*mut c_void, c_int);
type CbDisconnected = extern "C" fn(*mut c_void, c_int, u32, *const c_char, *const c_char);

#[repr(C)]
struct CapCallbacks {
    user: *mut c_void,
    connected: Option<CbConnected>,
    frame: Option<CbFrame>,
    resized: Option<CbResized>,
    pointer: Option<CbPointer>,
    pointer_default: Option<CbVoid>,
    certificate: Option<CbCert>,
    authenticate: Option<CbAuth>,
    consent: Option<CbConsent>,
    clip_remote_formats: Option<CbClipFormats>,
    clip_remote_data: Option<CbClipData>,
    clip_local_request: Option<CbClipReq>,
    disconnected: Option<CbDisconnected>,
}

extern "C" {
    fn cap_session_new(argc: c_int, argv: *mut *mut c_char, cb: *const CapCallbacks, error: *mut *const c_char) -> *mut CapSession;
    fn cap_session_start(s: *mut CapSession) -> c_int;
    fn cap_session_stop(s: *mut CapSession);
    fn cap_session_free(s: *mut CapSession);
    fn cap_frame_lock(s: *mut CapSession, w: *mut u32, h: *mut u32, stride: *mut u32) -> *const u8;
    fn cap_frame_unlock(s: *mut CapSession);
    fn cap_send_key(s: *mut CapSession, down: c_int, evdev: u32);
    fn cap_send_mouse_move(s: *mut CapSession, x: i32, y: i32);
    fn cap_send_mouse_button(s: *mut CapSession, button: c_int, down: c_int, x: i32, y: i32);
    fn cap_send_wheel(s: *mut CapSession, horizontal: c_int, delta: i32, x: i32, y: i32);
    fn cap_send_focus_in(s: *mut CapSession, lock_flags: u32);
    fn cap_send_ctrl_alt_del(s: *mut CapSession);
    fn cap_request_resize(s: *mut CapSession, w: u32, h: u32, scale: u32);
    fn cap_clip_announce(s: *mut CapSession, text: c_int, image: c_int, files: c_int);
    fn cap_clip_request(s: *mut CapSession, kind: c_int);
    fn cap_clip_provide(s: *mut CapSession, kind: c_int, data: *const u8, len: usize);
    fn strdup(s: *const c_char) -> *mut c_char;
}

const CLIP_TEXT: c_int = 1;
const CLIP_IMAGE: c_int = 2;
const CLIP_FILES: c_int = 3;

// ----------------------------------------------------------------------
// Thread bridge

pub enum Prompt {
    Certificate { host: String, port: u16, common_name: String, subject: String, issuer: String, fingerprint: String, changed: bool, reply: mpsc::Sender<i32> },
    Auth { gateway: bool, reply: mpsc::Sender<Option<(String, String, String)>> },
    Consent { text: String, reply: mpsc::Sender<bool> },
}

enum Msg {
    Connected,
    Frame,
    Resized,
    Pointer(Option<(Vec<u8>, u32, u32, u32, u32)>),
    PointerDefault,
    Prompt(Prompt),
    ClipRemote { text: bool, image: bool },
    ClipData { kind: c_int, data: Vec<u8> },
    ClipRequest(c_int),
    Disconnected { kind: c_int, code: u32, name: String, message: String },
}

struct Shared {
    tx: async_channel::Sender<Msg>,
    dirty: Mutex<Option<(i32, i32, i32, i32)>>,
    frame_pending: AtomicBool,
}

fn shared<'a>(user: *mut c_void) -> &'a Shared {
    // SAFETY: `user` is the Arc<Shared> pointer kept alive for the whole
    // lifetime of the CapSession (released only after cap_session_free).
    unsafe { &*(user as *const Shared) }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

extern "C" fn cb_connected(user: *mut c_void, _w: u32, _h: u32) {
    let _ = shared(user).tx.send_blocking(Msg::Connected);
}

extern "C" fn cb_frame(user: *mut c_void, x: i32, y: i32, w: i32, h: i32) {
    let sh = shared(user);
    {
        let mut d = sh.dirty.lock().unwrap();
        *d = Some(match *d {
            None => (x, y, x + w, y + h),
            Some((x1, y1, x2, y2)) => (x1.min(x), y1.min(y), x2.max(x + w), y2.max(y + h)),
        });
    }
    if !sh.frame_pending.swap(true, Ordering::AcqRel) {
        let _ = sh.tx.send_blocking(Msg::Frame);
    }
}

extern "C" fn cb_resized(user: *mut c_void, _w: u32, _h: u32) {
    let _ = shared(user).tx.send_blocking(Msg::Resized);
}

extern "C" fn cb_pointer(user: *mut c_void, data: *const u8, w: u32, h: u32, hx: u32, hy: u32) {
    let msg = if data.is_null() || w == 0 || h == 0 {
        Msg::Pointer(None)
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(data, (w * h * 4) as usize) }.to_vec();
        Msg::Pointer(Some((bytes, w, h, hx, hy)))
    };
    let _ = shared(user).tx.send_blocking(msg);
}

extern "C" fn cb_pointer_default(user: *mut c_void) {
    let _ = shared(user).tx.send_blocking(Msg::PointerDefault);
}

extern "C" fn cb_certificate(
    user: *mut c_void,
    host: *const c_char,
    port: u16,
    cn: *const c_char,
    subject: *const c_char,
    issuer: *const c_char,
    fp: *const c_char,
    changed: c_int,
) -> c_int {
    let (tx, rx) = mpsc::channel();
    let p = Prompt::Certificate {
        host: cstr(host),
        port,
        common_name: cstr(cn),
        subject: cstr(subject),
        issuer: cstr(issuer),
        fingerprint: cstr(fp),
        changed: changed != 0,
        reply: tx,
    };
    if shared(user).tx.send_blocking(Msg::Prompt(p)).is_err() {
        return 0;
    }
    rx.recv().unwrap_or(0)
}

extern "C" fn cb_authenticate(
    user: *mut c_void,
    gateway: c_int,
    u: *mut *mut c_char,
    d: *mut *mut c_char,
    p: *mut *mut c_char,
) -> c_int {
    let (tx, rx) = mpsc::channel();
    if shared(user)
        .tx
        .send_blocking(Msg::Prompt(Prompt::Auth { gateway: gateway != 0, reply: tx }))
        .is_err()
    {
        return 0;
    }
    match rx.recv() {
        Ok(Some((user_, domain, pass))) => {
            let dup = |s: String| {
                let c = CString::new(s.replace('\0', "")).unwrap_or_default();
                unsafe { strdup(c.as_ptr()) }
            };
            unsafe {
                *u = dup(user_);
                *d = dup(domain);
                *p = dup(pass);
            }
            1
        }
        _ => 0,
    }
}

extern "C" fn cb_consent(user: *mut c_void, text: *const c_char) -> c_int {
    let (tx, rx) = mpsc::channel();
    if shared(user)
        .tx
        .send_blocking(Msg::Prompt(Prompt::Consent { text: cstr(text), reply: tx }))
        .is_err()
    {
        return 0;
    }
    rx.recv().map(|b| b as c_int).unwrap_or(0)
}

extern "C" fn cb_clip_formats(user: *mut c_void, text: c_int, image: c_int) {
    let _ = shared(user).tx.send_blocking(Msg::ClipRemote { text: text != 0, image: image != 0 });
}

extern "C" fn cb_clip_data(user: *mut c_void, kind: c_int, data: *const u8, len: usize) {
    let data = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    let _ = shared(user).tx.send_blocking(Msg::ClipData { kind, data });
}

extern "C" fn cb_clip_request(user: *mut c_void, kind: c_int) {
    let _ = shared(user).tx.send_blocking(Msg::ClipRequest(kind));
}

extern "C" fn cb_disconnected(user: *mut c_void, kind: c_int, code: u32, name: *const c_char, message: *const c_char) {
    let _ = shared(user).tx.send_blocking(Msg::Disconnected { kind, code, name: cstr(name), message: cstr(message) });
}

/// Owns the native session and the shared callback state.
struct Native {
    ptr: *mut CapSession,
    user: *const Shared,
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe {
            cap_session_free(self.ptr);
            drop(Arc::from_raw(self.user));
        }
    }
}

// ----------------------------------------------------------------------
// Session

type Handler = Box<dyn Fn(&EmbeddedSession, Event)>;

pub struct Inner {
    pub conn: Connection,
    pub transfer_dir: Option<PathBuf>,
    native: RefCell<Option<Native>>,
    state: Cell<State>,
    handler: RefCell<Option<Handler>>,
    log: RefCell<String>,
    user_stopped: Cell<bool>,
    connected_once: Cell<bool>,

    // widgets
    pub page: adw::NavigationPage,
    toolbar: adw::ToolbarView,
    title: adw::WindowTitle,
    overlay: gtk::Overlay,
    picture: RdpView,
    status: gtk::Box,
    status_label: gtk::Label,
    fullscreen_btn: gtk::ToggleButton,
    native_btn: gtk::ToggleButton,
    banner: adw::Banner,
    fit_check: RefCell<Option<glib::SourceId>>,

    texture: RefCell<Option<gdk::Texture>>,
    view_size: Cell<(i32, i32)>,
    /// Last size/scale requested from the server (avoid no-op resizes).
    last_layout: Cell<(u32, u32, u32)>,
    resize_source: RefCell<Option<glib::SourceId>>,
    pending_start: RefCell<Option<Credentials>>,
    pressed: RefCell<HashSet<u32>>,
    scroll_acc: Cell<(f64, f64)>,
    grab: Cell<bool>,
    inhibited: Cell<bool>,
    visible: Cell<bool>,
    ignore_clip_change: Cell<bool>,
    clip_handler: RefCell<Option<glib::SignalHandlerId>>,
    pending_answer: RefCell<Option<mpsc::Sender<i32>>>,
    pending_consent: RefCell<Option<mpsc::Sender<bool>>>,
    pending_auth: RefCell<Option<mpsc::Sender<Option<(String, String, String)>>>>,
}

#[derive(Clone)]
pub struct EmbeddedSession(Rc<Inner>);

impl PartialEq for EmbeddedSession {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for EmbeddedSession {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl EmbeddedSession {
    pub fn new(conn: Connection, transfer_dir: Option<PathBuf>) -> Self {
        let title = adw::WindowTitle::new(&conn.display_name(), "Conectando…");

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));

        let disconnect = gtk::Button::from_icon_name("system-shutdown-symbolic");
        disconnect.set_tooltip_text(Some("Desconectar"));
        disconnect.add_css_class("destructive-action");
        let fullscreen_btn = gtk::ToggleButton::builder()
            .icon_name("view-fullscreen-symbolic")
            .tooltip_text("Tela cheia (F11)")
            .build();
        let native_btn = gtk::ToggleButton::builder()
            .icon_name("zoom-original-symbolic")
            .tooltip_text("Tamanho real (1:1)")
            .build();
        let menu = gio::Menu::new();
        let s1 = gio::Menu::new();
        s1.append(Some("Enviar Ctrl+Alt+Del"), Some("session.cad"));
        s1.append(Some("Capturar atalhos do sistema"), Some("session.grab"));
        menu.append_section(None, &s1);
        let s2 = gio::Menu::new();
        s2.append(Some("Enviar arquivos…"), Some("session.files"));
        s2.append(Some("Ver log"), Some("session.log"));
        menu.append_section(None, &s2);
        let menu_btn = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .tooltip_text("Opções da sessão")
            .build();
        header.pack_end(&disconnect);
        header.pack_end(&menu_btn);
        header.pack_end(&fullscreen_btn);
        header.pack_end(&native_btn);

        let picture = RdpView::new();
        picture.add_css_class("rdp-view");

        let spinner = adw::Spinner::builder().width_request(48).height_request(48).build();
        let status_label = gtk::Label::new(Some("Conectando…"));
        status_label.add_css_class("title-3");
        let status = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        status.append(&spinner);
        status.append(&status_label);

        let scrolled = gtk::ScrolledWindow::builder()
            .child(&picture)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .hexpand(true)
            .vexpand(true)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&scrolled));
        overlay.add_overlay(&status);
        overlay.add_css_class("rdp-surface");

        let banner = adw::Banner::builder()
            .title("O servidor não acompanha o tamanho da janela, e a imagem está sendo reduzida. Para nitidez total, use a tela cheia ou o tamanho real.")
            .button_label("Tamanho real")
            .revealed(false)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&banner);
        content.append(&overlay);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&content));

        let page = adw::NavigationPage::builder()
            .title(conn.display_name())
            .tag(format!("session-{}", conn.id))
            .child(&toolbar)
            .build();

        let grab = conn.grab_keyboard;
        let this = EmbeddedSession(Rc::new(Inner {
            conn,
            transfer_dir,
            native: RefCell::new(None),
            state: Cell::new(State::Connecting),
            handler: RefCell::new(None),
            log: RefCell::new(String::new()),
            user_stopped: Cell::new(false),
            connected_once: Cell::new(false),
            page,
            toolbar,
            title,
            overlay,
            picture,
            status,
            status_label,
            fullscreen_btn,
            native_btn,
            banner,
            fit_check: RefCell::new(None),
            texture: RefCell::new(None),
            view_size: Cell::new((0, 0)),
            last_layout: Cell::new((0, 0, 0)),
            resize_source: RefCell::new(None),
            pending_start: RefCell::new(None),
            pressed: RefCell::new(HashSet::new()),
            scroll_acc: Cell::new((0.0, 0.0)),
            grab: Cell::new(grab),
            inhibited: Cell::new(false),
            visible: Cell::new(false),
            ignore_clip_change: Cell::new(false),
            clip_handler: RefCell::new(None),
            pending_answer: RefCell::new(None),
            pending_consent: RefCell::new(None),
            pending_auth: RefCell::new(None),
        }));

        this.setup_actions(&disconnect);
        this.setup_input();
        this.setup_resize();
        this.setup_page_signals();
        this.setup_clipboard();
        this
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }

    fn from_weak(w: &Weak<Inner>) -> Option<EmbeddedSession> {
        w.upgrade().map(EmbeddedSession)
    }

    pub fn connect_event<F: Fn(&EmbeddedSession, Event) + 'static>(&self, f: F) {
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
        if self.state.get() == s {
            return;
        }
        self.state.set(s);
        let (sub, label) = match s {
            State::Connecting => ("Conectando…", Some("Conectando…")),
            State::WaitingUser => ("Aguardando confirmação…", Some("Aguardando sua confirmação…")),
            State::Connected => ("", None),
            State::Ended => ("Desconectado", Some("Desconectado")),
        };
        let sub = if s == State::Connected { self.conn.address() } else { sub.to_string() };
        self.title.set_subtitle(&sub);
        match label {
            Some(l) => {
                self.status_label.set_label(l);
                self.status.set_visible(true);
            }
            None => self.status.set_visible(false),
        }
        self.emit(Event::StateChanged);
    }

    pub fn log(&self) -> String {
        self.log.borrow().clone()
    }

    fn append_log(&self, line: &str) {
        let mut l = self.log.borrow_mut();
        l.push_str(line);
        l.push('\n');
    }

    pub fn is_running(&self) -> bool {
        self.native.borrow().is_some()
    }

    fn with_native<R>(&self, f: impl FnOnce(*mut CapSession) -> R) -> Option<R> {
        self.native.borrow().as_ref().map(|n| f(n.ptr))
    }

    // ------------------------------------------------------------------
    // Lifecycle

    /// Start (or restart after an auth failure). Waits for the view to get a
    /// size first so the remote desktop matches it exactly.
    pub fn start(&self, creds: &Credentials) -> Result<(), String> {
        rdp::validate(&self.conn, creds)?;
        if let Some(dir) = &self.transfer_dir {
            let _ = std::fs::create_dir_all(dir);
        }
        if self.view_size.get().0 <= 0 {
            *self.pending_start.borrow_mut() = Some(creds.clone());
            let w = self.weak();
            glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                if let Some(s) = EmbeddedSession::from_weak(&w) {
                    if let Some(c) = s.pending_start.borrow_mut().take() {
                        if let Err(e) = s.start_now(&c) {
                            s.fail(&e);
                        }
                    }
                }
            });
            return Ok(());
        }
        self.start_now(creds)
    }

    fn fail(&self, message: &str) {
        self.append_log(&format!("» {message}"));
        self.set_state(State::Ended);
        self.emit(Event::Exited { code: -1, kind: ExitKind::Error, message: message.to_string() });
    }

    fn geometry(&self) -> Geometry {
        let (w, h) = self.view_size.get();
        let scale = self.surface_scale();
        Geometry {
            width: ((w.max(640) as f64) * scale).round() as u32,
            height: ((h.max(480) as f64) * scale).round() as u32,
            scale: (scale * 100.0).round() as u32,
        }
    }

    fn surface_scale(&self) -> f64 {
        self.picture.device_scale()
    }

    fn start_now(&self, creds: &Credentials) -> Result<(), String> {
        // Drop any previous native session (auth retry).
        self.native.borrow_mut().take();

        let geometry = self.geometry();
        let scale = if self.conn.scale_desktop >= 100 { self.conn.scale_desktop } else { geometry.scale };
        self.last_layout.set((geometry.width.max(640) & !1, geometry.height.max(480), scale));
        let args = rdp::build_args(
            &self.conn,
            creds,
            Engine::Embedded,
            self.transfer_dir.as_deref(),
            crate::APP_ID,
            Some(geometry),
        );
        self.append_log(&format!("» libfreerdp {}", rdp::redact(&args)));

        let mut cstrings: Vec<CString> = Vec::with_capacity(args.len() + 1);
        cstrings.push(CString::new("capivardp").unwrap());
        for a in &args {
            cstrings.push(CString::new(a.replace('\0', "")).map_err(|e| e.to_string())?);
        }
        let mut argv: Vec<*mut c_char> = cstrings.iter().map(|c| c.as_ptr() as *mut c_char).collect();

        let (tx, rx) = async_channel::unbounded::<Msg>();
        let sh = Arc::new(Shared { tx, dirty: Mutex::new(None), frame_pending: AtomicBool::new(false) });
        let user = Arc::into_raw(sh) as *const Shared;
        let cb = CapCallbacks {
            user: user as *mut c_void,
            connected: Some(cb_connected),
            frame: Some(cb_frame),
            resized: Some(cb_resized),
            pointer: Some(cb_pointer),
            pointer_default: Some(cb_pointer_default),
            certificate: Some(cb_certificate),
            authenticate: Some(cb_authenticate),
            consent: Some(cb_consent),
            clip_remote_formats: Some(cb_clip_formats),
            clip_remote_data: Some(cb_clip_data),
            clip_local_request: Some(cb_clip_request),
            disconnected: Some(cb_disconnected),
        };
        let mut err: *const c_char = std::ptr::null();
        let ptr = unsafe { cap_session_new(argv.len() as c_int, argv.as_mut_ptr(), &cb, &mut err) };
        if ptr.is_null() {
            unsafe { drop(Arc::from_raw(user)) };
            return Err(cstr(err));
        }
        let native = Native { ptr, user };
        if unsafe { cap_session_start(ptr) } == 0 {
            return Err("Não foi possível iniciar a thread RDP".into());
        }
        *self.native.borrow_mut() = Some(native);
        self.user_stopped.set(false);
        self.set_state(State::Connecting);

        // Main-thread message pump.
        let w = self.weak();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(s) = EmbeddedSession::from_weak(&w) else { break };
                let last = matches!(msg, Msg::Disconnected { .. });
                s.handle(msg, user);
                if last {
                    break;
                }
            }
        });
        Ok(())
    }

    pub fn stop(&self) {
        self.user_stopped.set(true);
        if self.with_native(|p| unsafe { cap_session_stop(p) }).is_none() {
            // Not started yet.
            self.pending_start.borrow_mut().take();
            self.set_state(State::Ended);
            self.emit(Event::Exited { code: 0, kind: ExitKind::Normal, message: "Desconectado".into() });
        }
    }

    /// Answer a certificate / consent prompt (same protocol as the external
    /// client: "Y", "T", "N").
    pub fn answer(&self, reply: &str) {
        if let Some(tx) = self.pending_answer.borrow_mut().take() {
            let _ = tx.send(match reply {
                "Y" => 1,
                "T" => 2,
                _ => 0,
            });
        }
        if let Some(tx) = self.pending_consent.borrow_mut().take() {
            let _ = tx.send(reply == "Y");
        }
        self.set_state(State::Connecting);
    }

    pub fn answer_auth(&self, creds: Option<(String, String, String)>) {
        if let Some(tx) = self.pending_auth.borrow_mut().take() {
            let _ = tx.send(creds);
        }
        self.set_state(State::Connecting);
    }

    pub fn send_ctrl_alt_del(&self) {
        self.with_native(|p| unsafe { cap_send_ctrl_alt_del(p) });
    }

    fn handle(&self, msg: Msg, user: *const Shared) {
        match msg {
            Msg::Connected => {
                self.connected_once.set(true);
                self.append_log("» Conectado");
                self.set_state(State::Connected);
                self.picture.grab_focus();
                self.send_focus();
                self.announce_clipboard();
                // Match the remote size to the view if it changed while connecting.
                self.schedule_resize(50);
            }
            Msg::Frame => {
                // SAFETY: `user` belongs to the current native session (the
                // pump ends with it).
                let sh = unsafe { &*user };
                sh.frame_pending.store(false, Ordering::Release);
                let dirty = sh.dirty.lock().unwrap().take();
                // Detached: skip the copy; a full frame is taken on return.
                if self.visible.get() {
                    self.update_frame(dirty);
                }
            }
            Msg::Resized => {
                self.texture.borrow_mut().take();
                self.update_frame(None);
            }
            Msg::Pointer(Some((data, w, h, hx, hy))) => {
                let bytes = glib::Bytes::from_owned(data);
                let tex = gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::B8g8r8a8, &bytes, (w * 4) as usize);
                let cursor = gdk::Cursor::from_texture(&tex, hx as i32, hy as i32, None);
                self.picture.set_cursor(Some(&cursor));
            }
            Msg::Pointer(None) => self.picture.set_cursor_from_name(Some("none")),
            Msg::PointerDefault => self.picture.set_cursor(None),
            Msg::Prompt(p) => self.handle_prompt(p),
            Msg::ClipRemote { text, image } => {
                if !self.conn.clipboard {
                    return;
                }
                if text {
                    self.with_native(|p| unsafe { cap_clip_request(p, CLIP_TEXT) });
                } else if image {
                    self.with_native(|p| unsafe { cap_clip_request(p, CLIP_IMAGE) });
                }
            }
            Msg::ClipData { kind, data } => self.set_local_clipboard(kind, data),
            Msg::ClipRequest(kind) => self.provide_clipboard(kind),
            Msg::Disconnected { kind, code, name, message } => {
                self.append_log(&format!("» Desconectado: {name} {message} (0x{code:08X})"));
                self.native.borrow_mut().take();
                self.release_inhibit();
                let (kind, text) = if self.user_stopped.get() {
                    (ExitKind::Normal, "Desconectado".to_string())
                } else {
                    match kind {
                        1 => (ExitKind::Auth, translate_error(&name, &message)),
                        2 => (ExitKind::Error, translate_error(&name, &message)),
                        _ => (ExitKind::Normal, translate_error(&name, &message)),
                    }
                };
                self.set_state(State::Ended);
                self.emit(Event::Exited { code: code as i32, kind, message: text });
            }
        }
    }

    fn handle_prompt(&self, p: Prompt) {
        self.set_state(State::WaitingUser);
        match p {
            Prompt::Certificate { host, port, common_name, subject, issuer, fingerprint, changed, reply } => {
                *self.pending_answer.borrow_mut() = Some(reply);
                let details = format!(
                    "Servidor: {host}:{port}\nNome comum: {common_name}\nAssunto: {subject}\nEmissor: {issuer}\nImpressão digital: {fingerprint}"
                );
                self.emit(Event::Certificate { details, changed });
            }
            Prompt::Consent { text, reply } => {
                *self.pending_consent.borrow_mut() = Some(reply);
                self.emit(Event::Consent { text });
            }
            Prompt::Auth { gateway, reply } => {
                *self.pending_auth.borrow_mut() = Some(reply);
                self.emit(Event::Authenticate { gateway });
            }
        }
    }

    // ------------------------------------------------------------------
    // Rendering

    fn update_frame(&self, dirty: Option<(i32, i32, i32, i32)>) {
        let Some(ptr) = self.native.borrow().as_ref().map(|n| n.ptr) else { return };
        let (mut w, mut h, mut stride) = (0u32, 0u32, 0u32);
        let data = unsafe { cap_frame_lock(ptr, &mut w, &mut h, &mut stride) };
        if data.is_null() || w == 0 || h == 0 {
            unsafe { cap_frame_unlock(ptr) };
            return;
        }
        let bytes = glib::Bytes::from(unsafe { std::slice::from_raw_parts(data, (stride * h) as usize) });
        unsafe { cap_frame_unlock(ptr) };

        let mut builder = gdk::MemoryTextureBuilder::new()
            .set_bytes(Some(&bytes))
            .set_width(w as i32)
            .set_height(h as i32)
            .set_stride(stride as usize)
            .set_format(gdk::MemoryFormat::B8g8r8x8);
        let prev = self.texture.borrow().clone();
        if let (Some(prev), Some((x1, y1, x2, y2))) = (prev, dirty) {
            if prev.width() == w as i32 && prev.height() == h as i32 {
                let rect = gtk::cairo::RectangleInt::new(x1, y1, x2 - x1, y2 - y1);
                builder = builder
                    .set_update_texture(Some(&prev))
                    .set_update_region(Some(&gtk::cairo::Region::create_rectangle(&rect)));
            }
        }
        let tex = builder.build();
        let resized = self.texture.borrow().as_ref().map(|t| (t.width(), t.height())) != Some((tex.width(), tex.height()));
        self.picture.set_texture(Some(tex.clone()));
        *self.texture.borrow_mut() = Some(tex);
        if resized {
            self.schedule_fit_check();
        }
    }

    /// Widget coordinates -> remote desktop coordinates.
    fn map_point(&self, x: f64, y: f64) -> (i32, i32) {
        self.picture.map_point(x, y)
    }

    /// If the image keeps being scaled (server ignores resizes, e.g. GNOME
    /// screen sharing), offer the 1:1 view.
    fn schedule_fit_check(&self) {
        if let Some(id) = self.fit_check.borrow_mut().take() {
            id.remove();
        }
        let w = self.weak();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.fit_check.borrow_mut().take();
            let show = s.state() == State::Connected
                && !s.picture.is_native()
                && !s.fullscreen_btn.is_active()
                && !s.picture.fits();
            s.banner.set_revealed(show);
        });
        *self.fit_check.borrow_mut() = Some(id);
    }

    // ------------------------------------------------------------------
    // Resize

    fn setup_resize(&self) {
        let w = self.weak();
        self.picture.connect_resized(move |width, height| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.schedule_fit_check();
            // In 1:1 mode the view takes the remote size: not a window resize.
            if s.picture.is_native() {
                return;
            }
            s.view_size.set((width, height));
            if let Some(c) = s.pending_start.borrow_mut().take() {
                let s2 = s.clone();
                glib::idle_add_local_once(move || {
                    if let Err(e) = s2.start_now(&c) {
                        s2.fail(&e);
                    }
                });
                return;
            }
            s.schedule_resize(300);
        });
    }

    fn schedule_resize(&self, delay_ms: u64) {
        if !self.conn.dynamic_resolution || !self.is_running() || self.picture.is_native() {
            return;
        }
        if let Some(id) = self.resize_source.borrow_mut().take() {
            id.remove();
        }
        let w = self.weak();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(delay_ms), move || {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.resize_source.borrow_mut().take();
            let g = s.geometry();
            let scale = if s.conn.scale_desktop >= 100 { s.conn.scale_desktop } else { g.scale };
            let layout = (g.width & !1, g.height, scale);
            if s.last_layout.get() == layout {
                return;
            }
            // Not visible (detached): keep the remote size as it is.
            if !s.visible.get() {
                return;
            }
            s.last_layout.set(layout);
            s.with_native(|p| unsafe { cap_request_resize(p, layout.0, layout.1, layout.2) });
        });
        *self.resize_source.borrow_mut() = Some(id);
    }

    // ------------------------------------------------------------------
    // Input

    fn lock_flags(&self) -> u32 {
        let Some(kbd) = self.picture.display().default_seat().and_then(|s| s.keyboard()) else { return 0 };
        let mut f = 0;
        if kbd.is_scroll_locked() {
            f |= 1;
        }
        if kbd.is_num_locked() {
            f |= 2;
        }
        if kbd.is_caps_locked() {
            f |= 4;
        }
        f
    }

    fn send_focus(&self) {
        let flags = self.lock_flags();
        self.with_native(|p| unsafe { cap_send_focus_in(p, flags) });
    }

    fn release_all_keys(&self) {
        let keys: Vec<u32> = self.pressed.borrow_mut().drain().collect();
        for k in keys {
            self.with_native(|p| unsafe { cap_send_key(p, 0, k) });
        }
    }

    fn toplevel(&self) -> Option<gdk::Toplevel> {
        self.picture.root()?.surface()?.downcast::<gdk::Toplevel>().ok()
    }

    fn apply_inhibit(&self) {
        if self.grab.get() && !self.inhibited.get() && self.state() == State::Connected {
            if let Some(t) = self.toplevel() {
                t.inhibit_system_shortcuts(None::<&gdk::Event>);
                self.inhibited.set(true);
            }
        }
    }

    fn release_inhibit(&self) {
        if self.inhibited.get() {
            if let Some(t) = self.toplevel() {
                t.restore_system_shortcuts();
            }
            self.inhibited.set(false);
        }
    }

    fn setup_input(&self) {
        // Keyboard: capture phase so window shortcuts don't steal keys.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = self.weak();
        keys.connect_key_pressed(move |_, keyval, keycode, _state| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return glib::Propagation::Proceed };
            if !s.is_running() {
                return glib::Propagation::Proceed;
            }
            // F11 toggles fullscreen locally.
            if keyval == gdk::Key::F11 {
                s.fullscreen_btn.set_active(!s.fullscreen_btn.is_active());
                return glib::Propagation::Stop;
            }
            let code = keycode.saturating_sub(8);
            s.pressed.borrow_mut().insert(code);
            s.with_native(|p| unsafe { cap_send_key(p, 1, code) });
            glib::Propagation::Stop
        });
        let w = self.weak();
        keys.connect_key_released(move |_, keyval, keycode, _| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            if keyval == gdk::Key::F11 {
                return;
            }
            let code = keycode.saturating_sub(8);
            s.pressed.borrow_mut().remove(&code);
            s.with_native(|p| unsafe { cap_send_key(p, 0, code) });
        });
        self.overlay.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        let w = self.weak();
        focus.connect_enter(move |_| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.send_focus();
                s.apply_inhibit();
            }
        });
        let w = self.weak();
        focus.connect_leave(move |_| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.release_all_keys();
                s.release_inhibit();
            }
        });
        self.picture.add_controller(focus);

        // Mouse motion
        let motion = gtk::EventControllerMotion::new();
        let w = self.weak();
        motion.connect_motion(move |_, x, y| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            // In fullscreen, reveal the header bar near the top edge.
            if s.fullscreen_btn.is_active() {
                if y < 6.0 {
                    s.toolbar.set_reveal_top_bars(true);
                } else if y > 80.0 {
                    s.toolbar.set_reveal_top_bars(false);
                }
            }
            let (rx, ry) = s.map_point(x, y);
            s.with_native(|p| unsafe { cap_send_mouse_move(p, rx, ry) });
        });
        self.picture.add_controller(motion);

        // Buttons
        let click = gtk::GestureClick::new();
        click.set_button(0);
        let w = self.weak();
        click.connect_pressed(move |g, _, x, y| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.picture.grab_focus();
            let (rx, ry) = s.map_point(x, y);
            let b = g.current_button() as c_int;
            s.with_native(|p| unsafe { cap_send_mouse_button(p, b, 1, rx, ry) });
        });
        let w = self.weak();
        click.connect_released(move |g, _, x, y| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            let (rx, ry) = s.map_point(x, y);
            let b = g.current_button() as c_int;
            s.with_native(|p| unsafe { cap_send_mouse_button(p, b, 0, rx, ry) });
        });
        self.picture.add_controller(click);

        // Wheel / touchpad
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let w = self.weak();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return glib::Propagation::Proceed };
            let per = if c.unit() == gdk::ScrollUnit::Wheel { 120.0 } else { 6.0 };
            let (mut ax, mut ay) = s.scroll_acc.get();
            ax += -dx * per;
            ay += -dy * per;
            let (ix, iy) = (ax.trunc() as i32, ay.trunc() as i32);
            ax -= ix as f64;
            ay -= iy as f64;
            s.scroll_acc.set((ax, ay));
            let pos = c.current_event().and_then(|e| e.position()).unwrap_or((0.0, 0.0));
            let (rx, ry) = s.map_point(pos.0, pos.1);
            if iy != 0 {
                s.with_native(|p| unsafe { cap_send_wheel(p, 0, iy, rx, ry) });
            }
            if ix != 0 {
                s.with_native(|p| unsafe { cap_send_wheel(p, 1, -ix, rx, ry) });
            }
            glib::Propagation::Stop
        });
        self.picture.add_controller(scroll);
    }

    // ------------------------------------------------------------------
    // Page / header

    fn setup_actions(&self, disconnect: &gtk::Button) {
        let group = gio::SimpleActionGroup::new();

        let cad = gio::SimpleAction::new("cad", None);
        let w = self.weak();
        cad.connect_activate(move |_, _| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.send_ctrl_alt_del();
            }
        });
        group.add_action(&cad);

        let grab = gio::SimpleAction::new_stateful("grab", None, &self.grab.get().to_variant());
        let w = self.weak();
        grab.connect_activate(move |a, _| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            let on = !s.grab.get();
            s.grab.set(on);
            a.set_state(&on.to_variant());
            if on {
                s.apply_inhibit();
            } else {
                s.release_inhibit();
            }
        });
        group.add_action(&grab);

        let files = gio::SimpleAction::new("files", None);
        let w = self.weak();
        files.connect_activate(move |_, _| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.emit(Event::RequestSendFiles);
            }
        });
        group.add_action(&files);

        let log = gio::SimpleAction::new("log", None);
        let w = self.weak();
        log.connect_activate(move |_, _| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.emit(Event::RequestLog);
            }
        });
        group.add_action(&log);
        self.page.insert_action_group("session", Some(&group));

        let w = self.weak();
        disconnect.connect_clicked(move |_| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.stop();
            }
        });

        let w = self.weak();
        self.native_btn.connect_toggled(move |b| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.picture.set_native(b.is_active());
            s.banner.set_revealed(false);
            s.picture.grab_focus();
        });
        let w = self.weak();
        self.banner.connect_button_clicked(move |_| {
            if let Some(s) = EmbeddedSession::from_weak(&w) {
                s.native_btn.set_active(true);
            }
        });

        let w = self.weak();
        self.fullscreen_btn.connect_toggled(move |b| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            let Some(win) = s.page.root().and_downcast::<gtk::Window>() else { return };
            if b.is_active() {
                win.fullscreen();
                s.toolbar.set_reveal_top_bars(false);
                s.banner.set_revealed(false);
            } else {
                win.unfullscreen();
                s.toolbar.set_reveal_top_bars(true);
            }
            s.schedule_fit_check();
            s.picture.grab_focus();
        });
    }

    fn setup_page_signals(&self) {
        let w = self.weak();
        self.page.connect_shown(move |_| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.visible.set(true);
            s.picture.grab_focus();
            s.update_frame(None);
            s.announce_clipboard();
            // Only sends a layout if the size really changed while detached.
            s.schedule_resize(300);
            if s.conn.display_mode == "fullscreen" && !s.connected_once.get() {
                s.fullscreen_btn.set_active(true);
            }
        });
        let w = self.weak();
        self.page.connect_hidden(move |_| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.visible.set(false);
            s.release_all_keys();
            s.release_inhibit();
            if s.fullscreen_btn.is_active() {
                s.fullscreen_btn.set_active(false);
            }
            // No Suppress Output PDU here: GNOME Remote Desktop stops its
            // screen capture on it and takes seconds to restart. While
            // detached we simply skip drawing (see Msg::Frame).
        });
    }

    // ------------------------------------------------------------------
    // Clipboard

    fn clipboard(&self) -> gdk::Clipboard {
        self.picture.display().clipboard()
    }

    fn setup_clipboard(&self) {
        if !self.conn.clipboard {
            return;
        }
        let w = self.weak();
        let id = self.clipboard().connect_changed(move |_| {
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            if s.ignore_clip_change.replace(false) {
                return;
            }
            s.announce_clipboard();
        });
        *self.clip_handler.borrow_mut() = Some(id);
    }

    /// Tell the server what the local clipboard offers.
    pub fn announce_clipboard(&self) {
        if !self.conn.clipboard || !self.is_running() {
            return;
        }
        let Some(formats) = Some(self.clipboard().formats()) else { return };
        let text = formats.contain_mime_type("text/plain;charset=utf-8")
            || formats.contain_mime_type("text/plain")
            || formats.contains_type(glib::Type::STRING);
        let image = formats.contain_mime_type("image/png") || formats.contains_type(gdk::Texture::static_type());
        let files = self.conn.clipboard_files
            && (formats.contain_mime_type("text/uri-list") || formats.contains_type(gdk::FileList::static_type()));
        self.with_native(|p| unsafe { cap_clip_announce(p, text as c_int, image as c_int, files as c_int) });
    }

    fn set_local_clipboard(&self, kind: c_int, data: Vec<u8>) {
        let clip = self.clipboard();
        match kind {
            CLIP_TEXT => {
                let text = String::from_utf8_lossy(&data).into_owned();
                self.ignore_clip_change.set(true);
                clip.set_text(&text);
            }
            CLIP_IMAGE => match gdk::Texture::from_bytes(&glib::Bytes::from_owned(data)) {
                Ok(tex) => {
                    self.ignore_clip_change.set(true);
                    clip.set_texture(&tex);
                }
                Err(e) => self.append_log(&format!("» Imagem da área de transferência inválida: {e}")),
            },
            _ => {}
        }
    }

    fn provide_clipboard(&self, kind: c_int) {
        let clip = self.clipboard();
        let w = self.weak();
        glib::spawn_future_local(async move {
            let data: Option<Vec<u8>> = match kind {
                CLIP_TEXT => clip.read_text_future().await.ok().flatten().map(|t| t.as_bytes().to_vec()),
                CLIP_IMAGE => clip
                    .read_texture_future()
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.save_to_png_bytes().to_vec()),
                CLIP_FILES => read_mime(&clip, "text/uri-list").await,
                _ => None,
            };
            let Some(s) = EmbeddedSession::from_weak(&w) else { return };
            s.with_native(|p| unsafe {
                match &data {
                    Some(d) if !d.is_empty() => cap_clip_provide(p, kind, d.as_ptr(), d.len()),
                    _ => cap_clip_provide(p, kind, std::ptr::null(), 0),
                }
            });
        });
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(id) = self.clip_handler.borrow_mut().take() {
            self.picture.display().clipboard().disconnect(id);
        }
    }
}

async fn read_mime(clip: &gdk::Clipboard, mime: &str) -> Option<Vec<u8>> {
    let (stream, _) = clip.read_future(&[mime], glib::Priority::DEFAULT).await.ok()?;
    let mut out = Vec::new();
    loop {
        let bytes = stream.read_bytes_future(64 * 1024, glib::Priority::DEFAULT).await.ok()?;
        if bytes.is_empty() {
            break;
        }
        out.extend_from_slice(&bytes);
    }
    Some(out)
}

/// pt-BR messages for the most common FreeRDP errors.
fn translate_error(name: &str, fallback: &str) -> String {
    let msg = match name {
        "ERRCONNECT_DNS_ERROR" | "ERRCONNECT_DNS_NAME_NOT_FOUND" => "Servidor não encontrado (DNS)",
        "ERRCONNECT_CONNECT_FAILED" | "ERRCONNECT_CONNECT_TRANSPORT_FAILED" => "Não foi possível conectar ao servidor",
        "ERRCONNECT_AUTHENTICATION_FAILED" | "ERRCONNECT_LOGON_FAILURE" | "ERRCONNECT_WRONG_PASSWORD" => {
            "Usuário ou senha incorretos"
        }
        "ERRCONNECT_NO_OR_MISSING_CREDENTIALS" => "Credenciais necessárias",
        "ERRCONNECT_PASSWORD_EXPIRED" | "ERRCONNECT_PASSWORD_CERTAINLY_EXPIRED" => "A senha expirou",
        "ERRCONNECT_PASSWORD_MUST_CHANGE" => "É preciso trocar a senha antes de entrar",
        "ERRCONNECT_ACCOUNT_LOCKED_OUT" => "Conta bloqueada",
        "ERRCONNECT_ACCOUNT_DISABLED" => "Conta desativada",
        "ERRCONNECT_TLS_CONNECT_FAILED" => "Falha na conexão TLS / certificado rejeitado",
        "ERRCONNECT_SECURITY_NEGO_CONNECT_FAILED" => "Falha na negociação de segurança",
        "ERRCONNECT_CONNECT_CANCELLED" => "Conexão cancelada",
        "ERRCONNECT_INSUFFICIENT_PRIVILEGES" => "Privilégios insuficientes",
        "ERRCONNECT_KDC_UNREACHABLE" => "Servidor Kerberos (KDC) inacessível",
        "ERRINFO_LOGOFF_BY_USER" | "ERRINFO_RPC_INITIATED_LOGOFF" => "Sessão encerrada (logoff)",
        "ERRINFO_RPC_INITIATED_DISCONNECT" | "ERRINFO_RPC_INITIATED_DISCONNECT_BY_USER" => "Desconectado pelo servidor",
        "ERRINFO_DISCONNECTED_BY_OTHER_CONNECTION" => "Sessão assumida por outra conexão",
        "ERRINFO_IDLE_TIMEOUT" => "Desconectado por inatividade",
        "ERRINFO_LOGON_TIMEOUT" => "Tempo de logon esgotado",
        "ERRINFO_SERVER_INSUFFICIENT_PRIVILEGES" => "O usuário não tem permissão de acesso remoto",
        "ERRINFO_SERVER_FRESH_CREDENTIALS_REQUIRED" => "O servidor exige credenciais novas",
        "" if fallback.is_empty() => "Sessão encerrada",
        _ => return if fallback.is_empty() { name.to_string() } else { fallback.to_string() },
    };
    msg.to_string()
}
