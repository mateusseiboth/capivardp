// SPDX-License-Identifier: GPL-3.0-or-later
//! Connection model and JSON persistence.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk::glib;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedFolder {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub group: String,
    pub username: String,
    pub domain: String,
    pub save_password: bool,

    // RD Gateway
    pub gateway_enabled: bool,
    pub gateway_host: String,
    pub gateway_same_credentials: bool,
    pub gateway_username: String,
    pub gateway_domain: String,

    // Display
    /// window | fullscreen | multimon | monitors
    pub display_mode: String,
    pub monitors: Vec<u32>,
    pub span: bool,
    /// auto | WxH | custom
    pub resolution: String,
    pub width: u32,
    pub height: u32,
    pub dynamic_resolution: bool,
    pub smart_sizing: bool,
    /// 0 = automatic
    pub scale_desktop: u32,
    pub bpp: u32,

    // Performance
    /// avc444 | avc420 | rfx | progressive | auto | legacy
    pub codec: String,
    pub network: String,
    pub wallpaper: bool,
    pub themes: bool,
    pub font_smoothing: bool,
    pub aero: bool,
    pub window_drag: bool,
    pub menu_anims: bool,
    pub auto_reconnect: bool,

    // Devices
    pub clipboard: bool,
    pub clipboard_files: bool,
    /// local | remote | off
    pub audio: String,
    pub microphone: bool,
    pub webcam: bool,
    pub transfer_folder: bool,
    pub home_drive: bool,
    pub drives: Vec<SharedFolder>,
    pub printers: bool,
    pub smartcard: bool,
    pub usb: bool,

    // Input
    pub grab_keyboard: bool,
    pub keyboard_layout: String,
    pub multitouch: bool,
    pub mouse_relative: bool,

    // Advanced
    /// default | x11 | sdl
    pub engine: String,
    /// auto | nla | tls | rdp
    pub security: String,
    /// ask | tofu | ignore
    pub cert_policy: String,
    pub admin: bool,
    pub remote_app: String,
    pub remote_app_args: String,
    pub wol_mac: String,
    pub extra_args: String,

    pub last_used: u64,
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: String::new(),
            host: String::new(),
            port: 3389,
            group: String::new(),
            username: String::new(),
            domain: String::new(),
            save_password: true,
            gateway_enabled: false,
            gateway_host: String::new(),
            gateway_same_credentials: true,
            gateway_username: String::new(),
            gateway_domain: String::new(),
            display_mode: "window".into(),
            monitors: Vec::new(),
            span: false,
            resolution: "auto".into(),
            width: 1920,
            height: 1080,
            dynamic_resolution: true,
            smart_sizing: false,
            scale_desktop: 0,
            bpp: 32,
            codec: "avc444".into(),
            network: "auto".into(),
            wallpaper: true,
            themes: true,
            font_smoothing: true,
            aero: true,
            window_drag: true,
            menu_anims: false,
            auto_reconnect: true,
            clipboard: true,
            clipboard_files: true,
            audio: "local".into(),
            microphone: false,
            webcam: false,
            transfer_folder: true,
            home_drive: false,
            drives: Vec::new(),
            printers: false,
            smartcard: false,
            usb: false,
            grab_keyboard: true,
            keyboard_layout: String::new(),
            multitouch: false,
            mouse_relative: false,
            engine: "default".into(),
            security: "auto".into(),
            cert_policy: "ask".into(),
            admin: false,
            remote_app: String::new(),
            remote_app_args: String::new(),
            wol_mac: String::new(),
            extra_args: String::new(),
            last_used: 0,
        }
    }
}

impl Connection {
    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.clone()
        } else if !self.host.is_empty() {
            self.host.clone()
        } else {
            "Sem nome".into()
        }
    }

    pub fn address(&self) -> String {
        if self.port != 0 && self.port != 3389 {
            format!("{}:{}", self.host, self.port)
        } else {
            self.host.clone()
        }
    }

    pub fn subtitle(&self) -> String {
        let mut s = String::new();
        if !self.username.is_empty() {
            if !self.domain.is_empty() {
                s.push_str(&format!("{}\\", self.domain));
            }
            s.push_str(&self.username);
            s.push('@');
        }
        s.push_str(&self.address());
        if self.gateway_enabled && !self.gateway_host.is_empty() {
            s.push_str(&format!(" via {}", self.gateway_host));
        }
        s
    }

    /// Parse "host", "host:port" or "user@host:port" (quick connect).
    pub fn from_quick(input: &str) -> Option<Self> {
        let input = input.trim().trim_start_matches("rdp://");
        if input.is_empty() {
            return None;
        }
        let mut conn = Self::default();
        let hostpart = match input.rsplit_once('@') {
            Some((user, host)) => {
                match user.split_once('\\') {
                    Some((d, u)) => {
                        conn.domain = d.into();
                        conn.username = u.into();
                    }
                    None => conn.username = user.into(),
                }
                host
            }
            None => input,
        };
        // IPv6 in brackets: [::1]:3389
        if let Some(rest) = hostpart.strip_prefix('[') {
            let (h, tail) = rest.split_once(']')?;
            conn.host = h.into();
            if let Some(p) = tail.strip_prefix(':') {
                conn.port = p.parse().ok()?;
            }
        } else if hostpart.matches(':').count() == 1 {
            let (h, p) = hostpart.split_once(':')?;
            conn.host = h.into();
            conn.port = p.parse().ok()?;
        } else {
            conn.host = hostpart.into();
        }
        if conn.host.is_empty() {
            return None;
        }
        Some(conn)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// embedded | x11 | sdl
    pub engine: String,
    pub transfer_dir: String,
    pub hide_on_connect: bool,
    pub copy_to_clipboard_on_drop: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            engine: "embedded".into(),
            transfer_dir: default_transfer_dir().to_string_lossy().into_owned(),
            hide_on_connect: false,
            copy_to_clipboard_on_drop: true,
        }
    }
}

pub fn default_transfer_dir() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads)
        .unwrap_or_else(glib::home_dir)
        .join("CapivaRDP")
}

pub fn config_dir() -> PathBuf {
    // CAPIVARDP_CONFIG_DIR: alternate profile (e.g. demo data for screenshots).
    let dir = std::env::var_os("CAPIVARDP_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| glib::user_config_dir().join("capivardp"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[derive(Serialize, Deserialize, Default)]
struct StoreFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    connections: Vec<Connection>,
}

#[derive(Default)]
pub struct StoreInner {
    pub connections: Vec<Connection>,
    pub prefs: Preferences,
}

/// Shared, single-threaded store.
#[derive(Clone, Default)]
pub struct Store(Rc<RefCell<StoreInner>>);

impl Store {
    pub fn load() -> Self {
        let dir = config_dir();
        let conns_path = dir.join("connections.json");
        let connections = match std::fs::read_to_string(&conns_path) {
            Ok(text) => match serde_json::from_str::<StoreFile>(&text) {
                Ok(f) => f.connections,
                Err(e) => {
                    eprintln!("capivardp: connections.json inválido ({e}), salvando backup");
                    let _ = std::fs::rename(&conns_path, dir.join("connections.json.bak"));
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        let prefs = std::fs::read_to_string(dir.join("preferences.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Store(Rc::new(RefCell::new(StoreInner { connections, prefs })))
    }

    fn write_atomic(path: PathBuf, text: String) {
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)) {
            eprintln!("capivardp: falha ao salvar {}: {e}", path.display());
        }
    }

    pub fn save(&self) {
        let inner = self.0.borrow();
        let file = StoreFile {
            version: 1,
            connections: inner.connections.clone(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&file) {
            Self::write_atomic(config_dir().join("connections.json"), text);
        }
    }

    pub fn save_prefs(&self) {
        if let Ok(text) = serde_json::to_string_pretty(&self.0.borrow().prefs) {
            Self::write_atomic(config_dir().join("preferences.json"), text);
        }
    }

    pub fn prefs(&self) -> Preferences {
        self.0.borrow().prefs.clone()
    }

    pub fn set_prefs(&self, prefs: Preferences) {
        self.0.borrow_mut().prefs = prefs;
        self.save_prefs();
    }

    pub fn connections(&self) -> Vec<Connection> {
        self.0.borrow().connections.clone()
    }

    pub fn get(&self, id: &str) -> Option<Connection> {
        self.0.borrow().connections.iter().find(|c| c.id == id).cloned()
    }

    pub fn find(&self, key: &str) -> Option<Connection> {
        let k = key.to_lowercase();
        self.0
            .borrow()
            .connections
            .iter()
            .find(|c| c.id == key || c.name.to_lowercase() == k || c.host.to_lowercase() == k)
            .cloned()
    }

    pub fn upsert(&self, conn: Connection) {
        {
            let mut inner = self.0.borrow_mut();
            match inner.connections.iter_mut().find(|c| c.id == conn.id) {
                Some(slot) => *slot = conn,
                None => inner.connections.push(conn),
            }
        }
        self.save();
    }

    pub fn remove(&self, id: &str) {
        self.0.borrow_mut().connections.retain(|c| c.id != id);
        self.save();
    }

    pub fn touch(&self, id: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let found = {
            let mut inner = self.0.borrow_mut();
            match inner.connections.iter_mut().find(|c| c.id == id) {
                Some(c) => {
                    c.last_used = now;
                    true
                }
                None => false,
            }
        };
        if found {
            self.save();
        }
    }
}
