// SPDX-License-Identifier: GPL-3.0-or-later
//! Translates a [`Connection`] into FreeRDP 3 command line arguments and
//! interprets client exit codes.

use std::path::Path;

use crate::model::{Connection, Preferences};

pub const TRANSFER_DRIVE_NAME: &str = "CapivaRDP";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Rendered inside the CapivaRDP window (libfreerdp, see `embedded.rs`).
    Embedded,
    X11,
    Sdl,
}

impl Engine {
    pub fn resolve(conn: &Connection, prefs: &Preferences) -> Engine {
        let key = if conn.engine == "default" { prefs.engine.as_str() } else { conn.engine.as_str() };
        // Multi-monitor and RemoteApp need real top-level windows.
        let can_embed = matches!(conn.display_mode.as_str(), "window" | "fullscreen") && conn.remote_app.trim().is_empty();
        match key {
            "sdl" if Self::Sdl.binary().is_some() => Engine::Sdl,
            "x11" => Engine::X11,
            _ if can_embed => Engine::Embedded,
            _ => Engine::X11,
        }
    }

    fn candidates(self) -> &'static [&'static str] {
        match self {
            Engine::Embedded => &[],
            Engine::X11 => &["xfreerdp", "xfreerdp3"],
            Engine::Sdl => &["sdl-freerdp", "sdl3-freerdp", "sdl-freerdp3"],
        }
    }

    pub fn binary(self) -> Option<String> {
        let path = std::env::var("PATH").unwrap_or_else(|_| "/app/bin:/usr/bin".into());
        for name in self.candidates() {
            for dir in path.split(':') {
                let p = Path::new(dir).join(name);
                if p.is_file() {
                    return Some(p.to_string_lossy().into_owned());
                }
            }
        }
        None
    }
}

/// Credentials resolved right before launching (never stored in the model).
#[derive(Clone, Debug, Default)]
pub struct Credentials {
    pub username: String,
    pub domain: String,
    pub password: String,
    pub gateway_username: String,
    pub gateway_domain: String,
    pub gateway_password: String,
}

/// FreeRDP sub-option values (`/gateway:`, `/app:`) are comma separated and
/// the parser has no way to escape a comma inside a value.
fn subopt(value: &str) -> String {
    value.to_string()
}

/// Reject values that FreeRDP would split at a comma.
pub fn validate(conn: &Connection, creds: &Credentials) -> Result<(), String> {
    let mut bad = Vec::new();
    if conn.gateway_enabled {
        if conn.gateway_host.contains(',') {
            bad.push("servidor do gateway");
        }
        if !conn.gateway_same_credentials {
            if creds.gateway_username.contains(',') || creds.gateway_domain.contains(',') {
                bad.push("usuário/domínio do gateway");
            }
            if creds.gateway_password.contains(',') {
                bad.push("senha do gateway");
            }
        }
    }
    if conn.remote_app.contains(',') || conn.remote_app_args.contains(',') {
        bad.push("programa/argumentos do RemoteApp");
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "O FreeRDP não aceita vírgulas em: {}. Para o gateway, ative “Usar as mesmas credenciais” se possível.",
            bad.join(", ")
        ))
    }
}

/// Size of the embedded view, in device pixels, and its scale (percent).
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
}

/// Windows keyboard layout id guessed from the locale, used when the
/// connection does not set one (the embedded view sends physical scancodes).
pub fn layout_from_locale() -> Option<&'static str> {
    let lang = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))?;
    let l = lang.split('.').next().unwrap_or("");
    Some(match l {
        "pt_BR" => "0x416",
        "pt_PT" => "0x816",
        "en_US" => "0x409",
        "en_GB" => "0x809",
        "es_ES" => "0x40A",
        "es_MX" | "es_AR" | "es_CL" | "es_CO" => "0x80A",
        "fr_FR" => "0x40C",
        "de_DE" => "0x407",
        "it_IT" => "0x410",
        _ => return None,
    })
}

/// Build the argument list (one argument per entry, without the binary).
/// Passed to FreeRDP through `/args-from:fd:N`, so secrets never show up in
/// `/proc/<pid>/cmdline`.
pub fn build_args(
    conn: &Connection,
    creds: &Credentials,
    engine: Engine,
    transfer_dir: Option<&Path>,
    wm_class: &str,
    geometry: Option<Geometry>,
) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let mut push = |s: String| a.push(s);

    // --- Target & identity ---------------------------------------------
    push(format!("/v:{}", host_arg(&conn.host, conn.port)));
    if !creds.username.is_empty() {
        push(format!("/u:{}", creds.username));
    }
    if !creds.domain.is_empty() {
        push(format!("/d:{}", creds.domain));
    }
    if !creds.password.is_empty() {
        push(format!("/p:{}", creds.password));
    }
    if engine != Engine::Embedded {
        push(format!("/t:{} — CapivaRDP", conn.display_name()));
    }
    if engine == Engine::X11 {
        push(format!("/wm-class:{wm_class}"));
    }

    if conn.gateway_enabled && !conn.gateway_host.is_empty() {
        let mut gw = format!("/gateway:g:{},type:auto", subopt(&conn.gateway_host));
        if !conn.gateway_same_credentials {
            if !creds.gateway_username.is_empty() {
                gw.push_str(&format!(",u:{}", subopt(&creds.gateway_username)));
            }
            if !creds.gateway_domain.is_empty() {
                gw.push_str(&format!(",d:{}", subopt(&creds.gateway_domain)));
            }
            if !creds.gateway_password.is_empty() {
                gw.push_str(&format!(",p:{}", subopt(&creds.gateway_password)));
            }
        }
        push(gw);
    }

    match conn.security.as_str() {
        "nla" => push("/sec:nla".into()),
        "tls" => push("/sec:tls".into()),
        "rdp" => push("/sec:rdp".into()),
        _ => {}
    }
    match conn.cert_policy.as_str() {
        "tofu" => push("/cert:tofu".into()),
        "ignore" => push("/cert:ignore".into()),
        _ => {}
    }
    if conn.admin {
        push("/admin".into());
    }

    // --- Display ---------------------------------------------------------
    if engine == Engine::Embedded {
        let g = geometry.unwrap_or(Geometry { width: 1280, height: 800, scale: 100 });
        let fixed = !conn.dynamic_resolution && conn.display_mode == "window";
        let (w, h) = match conn.resolution.as_str() {
            "custom" if fixed => (conn.width.max(640), conn.height.max(480)),
            res if fixed && res.contains('x') => {
                let (w, h) = res.split_once('x').unwrap_or(("1920", "1080"));
                (w.parse().unwrap_or(1920), h.parse().unwrap_or(1080))
            }
            _ => (g.width.max(640) & !1, g.height.max(480)),
        };
        push(format!("/size:{w}x{h}"));
        if conn.dynamic_resolution {
            push("/dynamic-resolution".into());
        }
        let scale = if conn.scale_desktop >= 100 { conn.scale_desktop } else { g.scale };
        if scale > 100 {
            push(format!("/scale-desktop:{scale}"));
        }
        if conn.keyboard_layout.trim().is_empty() {
            if let Some(l) = layout_from_locale() {
                push(format!("/kbd:layout:{l}"));
            }
        }
    } else {
    match conn.display_mode.as_str() {
        "fullscreen" => push("/f".into()),
        "multimon" => {
            push("/f".into());
            push("/multimon".into());
        }
        "monitors" => {
            push("/f".into());
            push("/multimon".into());
            if !conn.monitors.is_empty() {
                let ids: Vec<String> = conn.monitors.iter().map(|m| m.to_string()).collect();
                push(format!("/monitors:{}", ids.join(",")));
            }
        }
        _ => match conn.resolution.as_str() {
            "auto" => push("/size:80%".into()),
            "custom" => push(format!("/size:{}x{}", conn.width.max(640), conn.height.max(480))),
            res => push(format!("/size:{res}")),
        },
    }
    if conn.span && conn.display_mode != "window" {
        push("/span".into());
    }
    let multimon = matches!(conn.display_mode.as_str(), "multimon" | "monitors");
    if conn.dynamic_resolution && !multimon && !conn.smart_sizing {
        push("/dynamic-resolution".into());
    }
    if conn.smart_sizing {
        push("/smart-sizing".into());
    }
    if conn.scale_desktop >= 100 {
        push(format!("/scale-desktop:{}", conn.scale_desktop));
    }
    push(format!("/bpp:{}", if conn.bpp == 0 { 32 } else { conn.bpp }));
    if engine == Engine::X11 && conn.display_mode != "window" {
        push("/floatbar:sticky:off,default:visible,show:fullscreen".into());
    }
    }

    // --- Performance -----------------------------------------------------
    match conn.codec.as_str() {
        "avc444" => push("/gfx:AVC444".into()),
        "avc420" => push("/gfx:AVC420".into()),
        "rfx" => push("/gfx:RFX".into()),
        "progressive" => push("/gfx:progressive".into()),
        "legacy" => push("-gfx".into()),
        _ => push("/gfx".into()),
    }
    push(format!("/network:{}", if conn.network.is_empty() { "auto" } else { &conn.network }));
    let flag = |on: bool, name: &str| format!("{}{}", if on { '+' } else { '-' }, name);
    push(flag(conn.wallpaper, "wallpaper"));
    push(flag(conn.themes, "themes"));
    push(flag(conn.font_smoothing, "fonts"));
    push(flag(conn.aero, "aero"));
    push(flag(conn.window_drag, "window-drag"));
    push(flag(conn.menu_anims, "menu-anims"));
    if conn.auto_reconnect {
        push("+auto-reconnect".into());
        push("/auto-reconnect-max-retries:20".into());
    }

    // --- Devices -------------------------------------------------------
    if conn.clipboard {
        let files = if conn.clipboard_files { "all" } else { "off" };
        push(format!("/clipboard:direction-to:all,files-to:{files}"));
    } else {
        push("-clipboard".into());
    }
    match conn.audio.as_str() {
        "remote" => push("/audio-mode:1".into()),
        "off" => push("/audio-mode:2".into()),
        _ => {
            push("/sound:sys:pulse".into());
            push("/audio-mode:0".into());
        }
    }
    if conn.microphone {
        push("/microphone:sys:pulse".into());
    }
    if conn.webcam {
        push("/dvc:rdpecam".into());
    }
    if conn.transfer_folder {
        if let Some(dir) = transfer_dir {
            push(format!("/drive:{TRANSFER_DRIVE_NAME},{}", dir.display()));
        }
    }
    if conn.home_drive {
        push("+home-drive".into());
    }
    for d in &conn.drives {
        if d.path.is_empty() {
            continue;
        }
        let name: String = d
            .name
            .chars()
            .map(|c| if c == ',' || c == '\\' || c == '/' { '_' } else { c })
            .collect();
        let name = if name.trim().is_empty() {
            Path::new(&d.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Pasta".into())
        } else {
            name
        };
        push(format!("/drive:{name},{}", d.path));
    }
    if conn.printers {
        push("/printer".into());
    }
    if conn.smartcard {
        push("/smartcard".into());
    }
    if conn.usb {
        push("/usb:auto".into());
    }

    // --- Input -----------------------------------------------------------
    if engine != Engine::Embedded {
        push(flag(conn.grab_keyboard, "grab-keyboard"));
    }
    if !conn.keyboard_layout.trim().is_empty() {
        push(format!("/kbd:layout:{}", conn.keyboard_layout.trim()));
    }
    if conn.multitouch {
        push("+multitouch".into());
        push("+gestures".into());
    }
    if conn.mouse_relative {
        push("+mouse-relative".into());
    }

    // --- RemoteApp -------------------------------------------------------
    if !conn.remote_app.trim().is_empty() {
        let prog = conn.remote_app.trim();
        let prog = if prog.starts_with("||") || prog.contains('\\') || prog.contains('.') {
            prog.to_string()
        } else {
            format!("||{prog}")
        };
        let mut app = format!("/app:program:{}", subopt(&prog));
        if !conn.remote_app_args.trim().is_empty() {
            app.push_str(&format!(",cmd:{}", subopt(conn.remote_app_args.trim())));
        }
        push(app);
    }

    push("/log-level:WARN".into());

    // --- User supplied extras (last so they can override) ------------
    if let Ok(extra) = shell_words::split(&conn.extra_args) {
        a.extend(extra);
    }
    a
}

fn host_arg(host: &str, port: u16) -> String {
    let h = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    if port == 0 || port == 3389 {
        h
    } else {
        format!("{h}:{port}")
    }
}

/// Human readable redacted command line, for the log viewer.
pub fn redact(args: &[String]) -> String {
    args.iter()
        .map(|s| {
            if s.starts_with("/p:") {
                "/p:********".to_string()
            } else if s.starts_with("/gateway:") && s.contains(",p:") {
                let idx = s.find(",p:").unwrap();
                let rest = &s[idx + 3..];
                let end = rest.find(',').map(|e| idx + 3 + e).unwrap_or(s.len());
                format!("{},p:********{}", &s[..idx], &s[end..])
            } else {
                s.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitKind {
    /// Normal end (user closed, logoff, ...). No message needed.
    Normal,
    /// Credentials were rejected: ask again.
    Auth,
    /// Something went wrong; show the message.
    Error,
}

/// Map an xfreerdp/sdl-freerdp exit code to a kind and a pt-BR message.
pub fn describe_exit(code: i32) -> (ExitKind, &'static str) {
    use ExitKind::*;
    match code {
        0 => (Normal, "Sessão encerrada"),
        1 => (Normal, "Desconectado pelo servidor"),
        2 => (Normal, "Sessão encerrada (logoff)"),
        3 => (Error, "Desconectado por inatividade"),
        4 => (Error, "Tempo de logon esgotado"),
        5 => (Normal, "Sessão assumida por outra conexão"),
        6 | 129 => (Error, "Sem memória"),
        7 => (Error, "Conexão recusada pelo servidor"),
        8 => (Error, "Conexão recusada (FIPS)"),
        9 => (Error, "O usuário não tem permissão de acesso remoto"),
        10 => (Auth, "O servidor exige credenciais novas"),
        11 => (Normal, "Desconectado pelo usuário"),
        12 => (Normal, "Desconectado"),
        16..=26 => (Error, "Erro de licenciamento do servidor RDP"),
        32..=127 => (Error, "Erro do protocolo RDP"),
        128 => (Error, "Argumentos inválidos (verifique os argumentos extras)"),
        130 => (Error, "Erro de protocolo"),
        131 | 141 | 147 => (Error, "Não foi possível conectar ao servidor"),
        132 | 134 | 154 => (Auth, "Usuário ou senha incorretos"),
        133 => (Error, "Falha na negociação de segurança (tente outro modo em Avançado → Segurança)"),
        135 => (Error, "Conta bloqueada"),
        136 => (Error, "Falha antes de conectar"),
        138 => (Error, "Falha após conectar"),
        139 | 140 => (Error, "Servidor não encontrado (DNS)"),
        142 => (Error, "Erro na inicialização MCS"),
        143 => (Error, "Falha na conexão TLS / certificado rejeitado"),
        144 => (Error, "Privilégios insuficientes"),
        145 => (Normal, "Conexão cancelada"),
        148 | 152 => (Auth, "A senha expirou"),
        149 => (Auth, "É preciso trocar a senha antes de entrar"),
        150 => (Error, "Servidor Kerberos (KDC) inacessível"),
        151 => (Error, "Conta desativada"),
        153 => (Error, "Certificado do cliente revogado"),
        _ => (Error, "A sessão terminou com erro"),
    }
}

#[derive(Clone, Debug)]
pub struct RemoteMonitor {
    pub index: u32,
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub x: i32,
    pub y: i32,
    pub primary: bool,
}

/// Parse `/list:monitor` output of both clients:
/// `      * [0] 2560x1440\t+0+0` or `     * [0] [DP-1] 2560x1440\t+0+0`.
pub fn parse_monitor_list(out: &str) -> Vec<RemoteMonitor> {
    let mut res = Vec::new();
    for line in out.lines() {
        let t = line.trim();
        let primary = t.starts_with('*');
        let t = t.trim_start_matches('*').trim();
        let Some(rest) = t.strip_prefix('[') else { continue };
        let Some((idx, rest)) = rest.split_once(']') else { continue };
        let Ok(index) = idx.trim().parse::<u32>() else { continue };
        let mut rest = rest.trim();
        let mut name = String::new();
        if let Some(r) = rest.strip_prefix('[') {
            if let Some((n, r2)) = r.split_once(']') {
                name = n.to_string();
                rest = r2.trim();
            }
        }
        let mut parts = rest.split_whitespace();
        let Some(size) = parts.next() else { continue };
        let Some((w, h)) = size.split_once('x') else { continue };
        let pos = parts.next().unwrap_or("+0+0");
        let nums: Vec<i32> = pos
            .replace('+', " +")
            .replace('-', " -")
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        res.push(RemoteMonitor {
            index,
            name,
            width: w.parse().unwrap_or(0),
            height: h.parse().unwrap_or(0),
            x: nums.first().copied().unwrap_or(0),
            y: nums.get(1).copied().unwrap_or(0),
            primary,
        });
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors() {
        let m = parse_monitor_list("      * [0] 2560x1440\t+0+0\n        [1] 1920x1080\t+2560+-120\n");
        assert_eq!(m.len(), 2);
        assert!(m[0].primary);
        assert_eq!(m[1].x, 2560);
        assert_eq!(m[1].y, -120);
        let s = parse_monitor_list("listing 1 monitors:\n     * [0] [DP-1] 1920x1080\t+0+0\n");
        assert_eq!(s[0].name, "DP-1");
    }

    #[test]
    fn redaction() {
        let r = redact(&["/p:segredo".into(), "/gateway:g:gw,type:auto,u:x,p:abc,d:y".into()]);
        assert!(!r.contains("segredo") && !r.contains("abc"));
        assert!(r.contains("d:y"));
    }

    #[test]
    fn quick() {
        let c = Connection::from_quick("CORP\\joao@srv.local:3390").unwrap();
        assert_eq!((c.domain.as_str(), c.username.as_str(), c.host.as_str(), c.port), ("CORP", "joao", "srv.local", 3390));
        let c = Connection::from_quick("[fe80::1]:3389").unwrap();
        assert_eq!(c.host, "fe80::1");
    }
}

#[cfg(test)]
mod dump {
    use super::*;
    use crate::model::SharedFolder;

    /// `cargo test dump_args -- --ignored --nocapture` prints a maximal
    /// argument set, used to validate against the real FreeRDP parser.
    #[test]
    #[ignore]
    fn dump_args() {
        for (engine, mode) in [(Engine::X11, "monitors"), (Engine::Sdl, "window"), (Engine::X11, "fullscreen"), (Engine::Embedded, "window")] {
            let mut c = Connection::default();
            c.host = "127.0.0.1".into();
            c.port = 1;
            c.display_mode = mode.into();
            c.monitors = vec![0];
            c.resolution = "custom".into();
            c.scale_desktop = 150;
            c.gateway_enabled = true;
            c.gateway_host = "gw.example".into();
            c.gateway_same_credentials = false;
            c.microphone = true;
            c.webcam = true;
            c.home_drive = true;
            c.drives = vec![SharedFolder { name: "Tmp".into(), path: "/tmp".into() }];
            c.printers = true;
            c.smartcard = true;
            c.usb = true;
            c.multitouch = true;
            c.mouse_relative = true;
            c.keyboard_layout = "0x416".into();
            c.admin = true;
            c.security = "nla".into();
            c.cert_policy = "tofu".into();
            c.remote_app = "notepad".into();
            c.remote_app_args = "C:\\a b.txt".into();
            let creds = Credentials {
                username: "u".into(),
                domain: "d".into(),
                password: "p,w\"x".into(),
                gateway_username: "gu".into(),
                gateway_domain: "gd".into(),
                gateway_password: "g p".into(),
            };
            let args = build_args(&c, &creds, engine, Some(Path::new("/tmp")), "x.y.Z", Some(Geometry { width: 1600, height: 900, scale: 150 }));
            println!("=== {:?}", engine);
            for a in args {
                println!("{a}");
            }
        }
    }
}
