// SPDX-License-Identifier: GPL-3.0-or-later
//! Import / export of Microsoft `.rdp` files.

use std::collections::HashMap;

use crate::model::Connection;

/// Decode file bytes (UTF-16 LE/BE with BOM, or UTF-8).
fn decode(bytes: &[u8]) -> String {
    let utf16 = |be: bool, data: &[u8]| -> String {
        let units: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(false, rest),
        [0xFE, 0xFF, rest @ ..] => utf16(true, rest),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        // UTF-16 LE without BOM: every other byte is zero for ASCII text.
        _ if bytes.len() > 4 && bytes[1] == 0 && bytes[3] == 0 => utf16(false, bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

pub fn parse(bytes: &[u8], fallback_name: &str) -> Connection {
    let text = decode(bytes);
    let mut kv: HashMap<String, String> = HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, ':');
        if let (Some(k), Some(_t), Some(v)) = (parts.next(), parts.next(), parts.next()) {
            kv.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }
    let get = |k: &str| kv.get(k).cloned().unwrap_or_default();
    let int = |k: &str| kv.get(k).and_then(|v| v.parse::<i64>().ok());

    let mut c = Connection::default();
    let addr = {
        let a = get("full address");
        if a.is_empty() { get("alternate full address") } else { a }
    };
    if let Some(q) = Connection::from_quick(&addr) {
        c.host = q.host;
        c.port = q.port;
    }
    if let Some(p) = int("server port") {
        if c.port == 3389 {
            c.port = p as u16;
        }
    }
    let user = get("username");
    match user.split_once('\\') {
        Some((d, u)) => {
            c.domain = d.into();
            c.username = u.into();
        }
        None => c.username = user,
    }
    if !get("domain").is_empty() {
        c.domain = get("domain");
    }
    c.name = fallback_name.to_string();

    let gw = get("gatewayhostname");
    if !gw.is_empty() && int("gatewayusagemethod").unwrap_or(1) != 0 {
        c.gateway_enabled = true;
        c.gateway_host = gw;
        c.gateway_same_credentials = int("promptcredentialonce").unwrap_or(1) == 1;
    }

    let fullscreen = int("screen mode id").unwrap_or(2) == 2;
    let multimon = int("use multimon").unwrap_or(0) == 1;
    let selected = get("selectedmonitors");
    c.display_mode = match (fullscreen, multimon) {
        (_, true) if !selected.is_empty() => "monitors",
        (_, true) => "multimon",
        (true, false) => "fullscreen",
        (false, false) => "window",
    }
    .into();
    c.monitors = selected.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    c.span = int("span monitors").unwrap_or(0) == 1;
    if let (Some(w), Some(h)) = (int("desktopwidth"), int("desktopheight")) {
        if w > 0 && h > 0 {
            c.resolution = "custom".into();
            c.width = w as u32;
            c.height = h as u32;
        }
    }
    if let Some(v) = int("dynamic resolution") {
        c.dynamic_resolution = v == 1;
    }
    if let Some(v) = int("smart sizing") {
        c.smart_sizing = v == 1;
    }
    if let Some(v) = int("desktopscalefactor") {
        c.scale_desktop = v as u32;
    }
    if let Some(v) = int("session bpp") {
        c.bpp = v as u32;
    }
    if let Some(v) = int("disable wallpaper") {
        c.wallpaper = v == 0;
    }
    if let Some(v) = int("disable themes") {
        c.themes = v == 0;
    }
    if let Some(v) = int("allow font smoothing") {
        c.font_smoothing = v == 1;
    }
    if let Some(v) = int("allow desktop composition") {
        c.aero = v == 1;
    }
    if let Some(v) = int("disable full window drag") {
        c.window_drag = v == 0;
    }
    if let Some(v) = int("disable menu anims") {
        c.menu_anims = v == 0;
    }
    if let Some(v) = int("autoreconnection enabled") {
        c.auto_reconnect = v == 1;
    }
    if let Some(v) = int("redirectclipboard") {
        c.clipboard = v == 1;
    }
    c.audio = match int("audiomode").unwrap_or(0) {
        1 => "remote",
        2 => "off",
        _ => "local",
    }
    .into();
    c.microphone = int("audiocapturemode").unwrap_or(0) == 1;
    c.webcam = !get("camerastoredirect").is_empty();
    c.printers = int("redirectprinters").unwrap_or(0) == 1;
    c.smartcard = int("redirectsmartcards").unwrap_or(0) == 1;
    let drives = get("drivestoredirect");
    if drives == "*" || int("redirectdrives").unwrap_or(0) == 1 {
        c.home_drive = true;
    }
    if int("administrative session").unwrap_or(0) == 1 {
        c.admin = true;
    }
    match int("authentication level") {
        _ if int("enablecredsspsupport") == Some(0) => c.security = "tls".into(),
        _ => {}
    }
    if int("remoteapplicationmode").unwrap_or(0) == 1 {
        c.remote_app = get("remoteapplicationprogram");
        c.remote_app_args = get("remoteapplicationcmdline");
        let name = get("remoteapplicationname");
        if !name.is_empty() {
            c.name = name;
        }
    }
    c
}

pub fn export(c: &Connection) -> String {
    let mut out = Vec::<String>::new();
    let mut s = |k: &str, v: &str| out.push(format!("{k}:s:{v}"));
    s("full address", &c.address());
    if !c.username.is_empty() {
        s("username", &if c.domain.is_empty() { c.username.clone() } else { format!("{}\\{}", c.domain, c.username) });
    }
    if c.gateway_enabled {
        s("gatewayhostname", &c.gateway_host);
    }
    if !c.monitors.is_empty() {
        let ids: Vec<String> = c.monitors.iter().map(|m| m.to_string()).collect();
        s("selectedmonitors", &ids.join(","));
    }
    if !c.remote_app.is_empty() {
        s("remoteapplicationprogram", &c.remote_app);
        s("remoteapplicationname", &c.display_name());
        if !c.remote_app_args.is_empty() {
            s("remoteapplicationcmdline", &c.remote_app_args);
        }
    }
    if c.home_drive || !c.drives.is_empty() {
        s("drivestoredirect", "*");
    }
    if c.webcam {
        s("camerastoredirect", "*");
    }

    let b = |v: bool| if v { 1 } else { 0 };
    let mut i = |k: &str, v: i64| out.push(format!("{k}:i:{v}"));
    i("server port", c.port as i64);
    i("gatewayusagemethod", if c.gateway_enabled { 1 } else { 0 });
    i("promptcredentialonce", b(c.gateway_same_credentials));
    i("screen mode id", if c.display_mode == "window" { 1 } else { 2 });
    i("use multimon", b(matches!(c.display_mode.as_str(), "multimon" | "monitors")));
    i("span monitors", b(c.span));
    if c.resolution == "custom" {
        i("desktopwidth", c.width as i64);
        i("desktopheight", c.height as i64);
    } else if let Some((w, h)) = c.resolution.split_once('x') {
        i("desktopwidth", w.parse().unwrap_or(1920));
        i("desktopheight", h.parse().unwrap_or(1080));
    }
    i("dynamic resolution", b(c.dynamic_resolution));
    i("smart sizing", b(c.smart_sizing));
    if c.scale_desktop >= 100 {
        i("desktopscalefactor", c.scale_desktop as i64);
    }
    i("session bpp", c.bpp as i64);
    i("disable wallpaper", b(!c.wallpaper));
    i("disable themes", b(!c.themes));
    i("allow font smoothing", b(c.font_smoothing));
    i("allow desktop composition", b(c.aero));
    i("disable full window drag", b(!c.window_drag));
    i("disable menu anims", b(!c.menu_anims));
    i("autoreconnection enabled", b(c.auto_reconnect));
    i("redirectclipboard", b(c.clipboard));
    i("audiomode", match c.audio.as_str() { "remote" => 1, "off" => 2, _ => 0 });
    i("audiocapturemode", b(c.microphone));
    i("redirectprinters", b(c.printers));
    i("redirectsmartcards", b(c.smartcard));
    i("administrative session", b(c.admin));
    i("remoteapplicationmode", b(!c.remote_app.is_empty()));
    out.join("\r\n") + "\r\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut c = Connection::default();
        c.host = "srv.example".into();
        c.port = 3390;
        c.username = "ana".into();
        c.domain = "CORP".into();
        c.display_mode = "monitors".into();
        c.monitors = vec![0, 2];
        let text = export(&c);
        let p = parse(text.as_bytes(), "x");
        assert_eq!(p.host, "srv.example");
        assert_eq!(p.port, 3390);
        assert_eq!(p.domain, "CORP");
        assert_eq!(p.display_mode, "monitors");
        assert_eq!(p.monitors, vec![0, 2]);
    }

    #[test]
    fn utf16() {
        let s = "full address:s:host1\r\nusername:s:bob\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let p = parse(&bytes, "n");
        assert_eq!(p.host, "host1");
        assert_eq!(p.username, "bob");
    }
}
