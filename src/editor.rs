// SPDX-License-Identifier: GPL-3.0-or-later
//! Connection editor dialog.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::model::{Connection, SharedFolder, Store};
use crate::rdp::Engine;
use crate::secrets;
use crate::session;
use crate::ui::{self, Combo};

const RESOLUTIONS: &[(&str, &str)] = &[
    ("auto", "Automática (80% da tela)"),
    ("1280x720", "1280 × 720 (HD)"),
    ("1366x768", "1366 × 768"),
    ("1600x900", "1600 × 900"),
    ("1920x1080", "1920 × 1080 (Full HD)"),
    ("2560x1440", "2560 × 1440 (QHD)"),
    ("3840x2160", "3840 × 2160 (4K)"),
    ("custom", "Personalizada"),
];

struct Widgets {
    // General
    name: adw::EntryRow,
    host: adw::EntryRow,
    port: adw::SpinRow,
    group: adw::EntryRow,
    username: adw::EntryRow,
    domain: adw::EntryRow,
    password: adw::PasswordEntryRow,
    save_password: adw::SwitchRow,
    gw: adw::ExpanderRow,
    gw_host: adw::EntryRow,
    gw_same: adw::SwitchRow,
    gw_user: adw::EntryRow,
    gw_domain: adw::EntryRow,
    gw_password: adw::PasswordEntryRow,
    // Display
    display_mode: Combo,
    monitor_checks: RefCell<Vec<(u32, gtk::CheckButton)>>,
    span: adw::SwitchRow,
    resolution: Combo,
    width: adw::SpinRow,
    height: adw::SpinRow,
    dynamic: adw::SwitchRow,
    smart: adw::SwitchRow,
    scale: Combo,
    bpp: Combo,
    // Performance
    codec: Combo,
    network: Combo,
    wallpaper: adw::SwitchRow,
    themes: adw::SwitchRow,
    fonts: adw::SwitchRow,
    aero: adw::SwitchRow,
    window_drag: adw::SwitchRow,
    menu_anims: adw::SwitchRow,
    reconnect: adw::SwitchRow,
    // Devices
    clipboard: adw::SwitchRow,
    clipboard_files: adw::SwitchRow,
    audio: Combo,
    microphone: adw::SwitchRow,
    webcam: adw::SwitchRow,
    transfer: adw::SwitchRow,
    home_drive: adw::SwitchRow,
    drives: RefCell<Vec<SharedFolder>>,
    drives_group: adw::PreferencesGroup,
    drive_rows: RefCell<Vec<adw::ActionRow>>,
    printers: adw::SwitchRow,
    smartcard: adw::SwitchRow,
    usb: adw::SwitchRow,
    // Input / advanced
    grab_keyboard: adw::SwitchRow,
    kbd_layout: adw::EntryRow,
    multitouch: adw::SwitchRow,
    mouse_relative: adw::SwitchRow,
    engine: Combo,
    security: Combo,
    cert: Combo,
    admin: adw::SwitchRow,
    remote_app: adw::EntryRow,
    remote_app_args: adw::EntryRow,
    wol: adw::EntryRow,
    extra: adw::EntryRow,
}

impl Widgets {
    fn collect(&self, base: &Connection) -> Connection {
        let mut c = base.clone();
        c.name = self.name.text().trim().into();
        let host = self.host.text().trim().to_string();
        // Allow "host:port" in the host field.
        match Connection::from_quick(&host) {
            Some(q) if q.username.is_empty() => {
                c.host = q.host;
                c.port = if q.port != 3389 { q.port } else { self.port.value() as u16 };
            }
            _ => {
                c.host = host;
                c.port = self.port.value() as u16;
            }
        }
        c.group = self.group.text().trim().into();
        c.username = self.username.text().trim().into();
        c.domain = self.domain.text().trim().into();
        c.save_password = self.save_password.is_active();
        c.gateway_enabled = self.gw.enables_expansion();
        c.gateway_host = self.gw_host.text().trim().into();
        c.gateway_same_credentials = self.gw_same.is_active();
        c.gateway_username = self.gw_user.text().trim().into();
        c.gateway_domain = self.gw_domain.text().trim().into();

        c.display_mode = self.display_mode.key();
        c.monitors = self
            .monitor_checks
            .borrow()
            .iter()
            .filter(|(_, b)| b.is_active())
            .map(|(i, _)| *i)
            .collect();
        c.span = self.span.is_active();
        c.resolution = self.resolution.key();
        c.width = self.width.value() as u32;
        c.height = self.height.value() as u32;
        c.dynamic_resolution = self.dynamic.is_active();
        c.smart_sizing = self.smart.is_active();
        c.scale_desktop = self.scale.key().parse().unwrap_or(0);
        c.bpp = self.bpp.key().parse().unwrap_or(32);

        c.codec = self.codec.key();
        c.network = self.network.key();
        c.wallpaper = self.wallpaper.is_active();
        c.themes = self.themes.is_active();
        c.font_smoothing = self.fonts.is_active();
        c.aero = self.aero.is_active();
        c.window_drag = self.window_drag.is_active();
        c.menu_anims = self.menu_anims.is_active();
        c.auto_reconnect = self.reconnect.is_active();

        c.clipboard = self.clipboard.is_active();
        c.clipboard_files = self.clipboard_files.is_active();
        c.audio = self.audio.key();
        c.microphone = self.microphone.is_active();
        c.webcam = self.webcam.is_active();
        c.transfer_folder = self.transfer.is_active();
        c.home_drive = self.home_drive.is_active();
        c.drives = self.drives.borrow().clone();
        c.printers = self.printers.is_active();
        c.smartcard = self.smartcard.is_active();
        c.usb = self.usb.is_active();

        c.grab_keyboard = self.grab_keyboard.is_active();
        c.keyboard_layout = self.kbd_layout.text().trim().into();
        c.multitouch = self.multitouch.is_active();
        c.mouse_relative = self.mouse_relative.is_active();
        c.engine = self.engine.key();
        c.security = self.security.key();
        c.cert_policy = self.cert.key();
        c.admin = self.admin.is_active();
        c.remote_app = self.remote_app.text().trim().into();
        c.remote_app_args = self.remote_app_args.text().trim().into();
        c.wol_mac = self.wol.text().trim().into();
        c.extra_args = self.extra.text().trim().into();
        c
    }

    fn update_sensitivity(&self) {
        let mode = self.display_mode.key();
        let window = mode == "window";
        self.resolution.row.set_visible(window);
        let custom = window && self.resolution.key() == "custom";
        self.width.set_visible(custom);
        self.height.set_visible(custom);
        self.span.set_visible(!window);
        let multimon = mode == "multimon" || mode == "monitors";
        self.dynamic.set_sensitive(!multimon && !self.smart.is_active());
        for (_, b) in self.monitor_checks.borrow().iter() {
            b.set_sensitive(mode == "monitors");
        }
        self.clipboard_files.set_sensitive(self.clipboard.is_active());
        let same = self.gw_same.is_active();
        self.gw_user.set_visible(!same);
        self.gw_domain.set_visible(!same);
        self.gw_password.set_visible(!same);
    }

    fn rebuild_drives(self: &Rc<Self>) {
        for row in self.drive_rows.borrow_mut().drain(..) {
            self.drives_group.remove(&row);
        }
        let drives = self.drives.borrow().clone();
        for (idx, d) in drives.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(if d.name.is_empty() { &d.path } else { &d.name })
                .subtitle(&d.path)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("folder-symbolic"));
            let rm = ui::icon_button("user-trash-symbolic", "Remover pasta");
            let me = Rc::downgrade(self);
            rm.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.drives.borrow_mut().remove(idx);
                    me.rebuild_drives();
                }
            });
            row.add_suffix(&rm);
            self.drives_group.add(&row);
            self.drive_rows.borrow_mut().push(row);
        }
    }
}

/// Open the editor. `on_save` runs with the final connection when the dialog
/// closes with a valid host.
pub fn open<F: Fn(Connection) + 'static>(
    parent: &impl IsA<gtk::Widget>,
    store: &Store,
    conn: Connection,
    is_new: bool,
    on_save: F,
) {
    let c = &conn;
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title(if is_new { "Nova conexão" } else { "Editar conexão" });
    dialog.set_search_enabled(true);
    dialog.set_content_width(640);

    // ---------------- General ----------------
    let general = ui::page("Geral", "network-server-symbolic");
    let server = ui::group("Servidor", "");
    let name = ui::entry("Nome", &c.name);
    let host = ui::entry("Endereço (host ou IP)", &c.host);
    let port = adw::SpinRow::with_range(1.0, 65535.0, 1.0);
    port.set_title("Porta");
    port.set_value(c.port as f64);
    let group = ui::entry("Grupo (opcional)", &c.group);
    server.add(&name);
    server.add(&host);
    server.add(&port);
    server.add(&group);
    general.add(&server);

    let creds = ui::group("Credenciais", "A senha é guardada no chaveiro do sistema");
    let username = ui::entry("Usuário", &c.username);
    let domain = ui::entry("Domínio", &c.domain);
    let password = adw::PasswordEntryRow::builder().title("Senha").build();
    let save_password = ui::switch("Lembrar senha", "", c.save_password);
    creds.add(&username);
    creds.add(&domain);
    creds.add(&password);
    creds.add(&save_password);
    general.add(&creds);

    let gwg = ui::group("Gateway", "");
    let gw = adw::ExpanderRow::builder()
        .title("RD Gateway")
        .subtitle("Conectar através de um Remote Desktop Gateway")
        .show_enable_switch(true)
        .enable_expansion(c.gateway_enabled)
        .expanded(c.gateway_enabled)
        .build();
    let gw_host = ui::entry("Servidor do gateway", &c.gateway_host);
    let gw_same = ui::switch("Usar as mesmas credenciais", "", c.gateway_same_credentials);
    let gw_user = ui::entry("Usuário do gateway", &c.gateway_username);
    let gw_domain = ui::entry("Domínio do gateway", &c.gateway_domain);
    let gw_password = adw::PasswordEntryRow::builder().title("Senha do gateway").build();
    gw.add_row(&gw_host);
    gw.add_row(&gw_same);
    gw.add_row(&gw_user);
    gw.add_row(&gw_domain);
    gw.add_row(&gw_password);
    gwg.add(&gw);
    general.add(&gwg);
    dialog.add(&general);

    // ---------------- Display ----------------
    let display = ui::page("Tela", "video-display-symbolic");
    let dg = ui::group("Modo de exibição", "");
    let display_mode = Combo::new(
        "Modo",
        "",
        &[
            ("window", "Janela"),
            ("fullscreen", "Tela cheia (monitor atual)"),
            ("multimon", "Tela cheia em todos os monitores"),
            ("monitors", "Tela cheia nos monitores escolhidos"),
        ],
        &c.display_mode,
    );
    let span = ui::switch(
        "Esticar em um único monitor virtual",
        "Combina os monitores em uma tela só (útil com servidores antigos)",
        c.span,
    );
    let resolution = Combo::new("Resolução", "", RESOLUTIONS, &c.resolution);
    let width = adw::SpinRow::with_range(640.0, 8192.0, 2.0);
    width.set_title("Largura");
    width.set_value(c.width as f64);
    let height = adw::SpinRow::with_range(480.0, 8192.0, 2.0);
    height.set_title("Altura");
    height.set_value(c.height as f64);
    dg.add(&display_mode.row);
    dg.add(&resolution.row);
    dg.add(&width);
    dg.add(&height);
    dg.add(&span);
    display.add(&dg);

    let mg = ui::group("Monitores", "Usado no modo “monitores escolhidos”. Detectando…");
    display.add(&mg);

    let qg = ui::group("Ajustes", "");
    let dynamic = ui::switch(
        "Resolução dinâmica",
        "A área de trabalho remota acompanha o tamanho da janela",
        c.dynamic_resolution,
    );
    let smart = ui::switch("Redimensionamento inteligente", "Escala a imagem em vez de mudar a resolução", c.smart_sizing);
    let scale = Combo::new(
        "Escala do desktop remoto",
        "",
        &[
            ("0", "Automática"),
            ("100", "100%"),
            ("125", "125%"),
            ("150", "150%"),
            ("175", "175%"),
            ("200", "200%"),
            ("250", "250%"),
            ("300", "300%"),
        ],
        &c.scale_desktop.to_string(),
    );
    let bpp = Combo::new(
        "Profundidade de cor",
        "",
        &[("32", "32 bits (true color)"), ("24", "24 bits"), ("16", "16 bits"), ("15", "15 bits")],
        &c.bpp.to_string(),
    );
    qg.add(&dynamic);
    qg.add(&smart);
    qg.add(&scale.row);
    qg.add(&bpp.row);
    display.add(&qg);
    dialog.add(&display);

    // ---------------- Performance ----------------
    let perf = ui::page("Desempenho", "speedometer-symbolic");
    let pg = ui::group("Gráficos", "");
    let codec = Combo::new(
        "Codec de vídeo",
        "",
        &[
            ("avc444", "H.264 AVC444 — melhor qualidade (recomendado)"),
            ("avc420", "H.264 AVC420 — menos banda"),
            ("progressive", "Progressive (RemoteFX progressivo)"),
            ("rfx", "RemoteFX"),
            ("auto", "Automático"),
            ("legacy", "Legado (sem pipeline gráfico)"),
        ],
        &c.codec,
    );
    let network = Combo::new(
        "Tipo de rede",
        "Ajusta compressão e efeitos automaticamente",
        &[
            ("auto", "Detectar automaticamente"),
            ("lan", "Rede local (LAN)"),
            ("broadband-high", "Banda larga rápida"),
            ("wan", "WAN"),
            ("broadband-low", "Banda larga lenta"),
            ("modem", "Modem / conexão muito lenta"),
        ],
        &c.network,
    );
    pg.add(&codec.row);
    pg.add(&network.row);
    perf.add(&pg);

    let eg = ui::group("Efeitos visuais", "Desligar efeitos economiza banda");
    let wallpaper = ui::switch("Papel de parede", "", c.wallpaper);
    let themes = ui::switch("Temas visuais", "", c.themes);
    let fonts = ui::switch("Suavização de fontes (ClearType)", "", c.font_smoothing);
    let aero = ui::switch("Composição da área de trabalho", "Transparências e sombras", c.aero);
    let window_drag = ui::switch("Mostrar conteúdo ao arrastar janelas", "", c.window_drag);
    let menu_anims = ui::switch("Animações de menus", "", c.menu_anims);
    for w in [&wallpaper, &themes, &fonts, &aero, &window_drag, &menu_anims] {
        eg.add(w);
    }
    perf.add(&eg);
    let rg = ui::group("Conexão", "");
    let reconnect = ui::switch("Reconectar automaticamente", "Se a rede cair, tenta voltar à sessão", c.auto_reconnect);
    rg.add(&reconnect);
    perf.add(&rg);
    dialog.add(&perf);

    // ---------------- Devices ----------------
    let devices = ui::page("Dispositivos", "drive-harddisk-symbolic");
    let cg = ui::group("Área de transferência", "");
    let clipboard = ui::switch("Compartilhar área de transferência", "Copiar e colar texto e imagens", c.clipboard);
    let clipboard_files = ui::switch(
        "Copiar e colar arquivos",
        "Copie arquivos aqui e cole com Ctrl+V na máquina remota",
        c.clipboard_files,
    );
    cg.add(&clipboard);
    cg.add(&clipboard_files);
    devices.add(&cg);

    let ag = ui::group("Áudio e vídeo", "");
    let audio = Combo::new(
        "Som",
        "",
        &[("local", "Tocar neste computador"), ("remote", "Tocar no computador remoto"), ("off", "Sem som")],
        &c.audio,
    );
    let microphone = ui::switch("Microfone", "Envia o microfone deste computador", c.microphone);
    let webcam = ui::switch("Webcam", "Redireciona câmeras (requer Windows 11 / Server 2022+)", c.webcam);
    ag.add(&audio.row);
    ag.add(&microphone);
    ag.add(&webcam);
    devices.add(&ag);

    let drives_group = ui::group("Pastas compartilhadas", "Aparecem em “Este Computador” como \\\\tsclient\\nome");
    let transfer = ui::switch(
        "Pasta de transferência (arrastar e soltar)",
        "Arquivos soltos na janela do CapivaRDP aparecem em \\\\tsclient\\CapivaRDP",
        c.transfer_folder,
    );
    let home_drive = ui::switch("Compartilhar pasta pessoal", "", c.home_drive);
    let add_drive = ui::icon_button("list-add-symbolic", "Adicionar pasta");
    drives_group.set_header_suffix(Some(&add_drive));
    drives_group.add(&transfer);
    drives_group.add(&home_drive);
    devices.add(&drives_group);

    let og = ui::group("Outros dispositivos", "");
    let printers = ui::switch("Impressoras", "Disponibiliza as impressoras CUPS deste computador", c.printers);
    let smartcard = ui::switch("Smartcard", "Leitores de cartão e tokens (PC/SC)", c.smartcard);
    let usb = ui::switch("Dispositivos USB", "Redireciona dispositivos USB conectados (experimental)", c.usb);
    og.add(&printers);
    og.add(&smartcard);
    og.add(&usb);
    devices.add(&og);
    dialog.add(&devices);

    // ---------------- Advanced ----------------
    let adv = ui::page("Avançado", "preferences-other-symbolic");
    let ig = ui::group("Entrada", "");
    let grab_keyboard = ui::switch(
        "Capturar atalhos do sistema",
        "Alt+Tab, tecla Super etc. vão para a máquina remota",
        c.grab_keyboard,
    );
    let kbd_layout = ui::entry("Layout de teclado remoto (ex.: 0x416)", &c.keyboard_layout);
    let multitouch = ui::switch("Multitoque e gestos", "", c.multitouch);
    let mouse_relative = ui::switch("Mouse relativo", "Útil para jogos e programas 3D", c.mouse_relative);
    ig.add(&grab_keyboard);
    ig.add(&kbd_layout);
    ig.add(&multitouch);
    ig.add(&mouse_relative);
    adv.add(&ig);

    let sg = ui::group("Sessão e segurança", "");
    let engine = Combo::new(
        "Motor de exibição",
        "",
        &[
            ("default", "Padrão (das preferências)"),
            ("embedded", "Na janela do CapivaRDP"),
            ("x11", "Janela X11 separada (XWayland)"),
            ("sdl", "Janela SDL3 separada (Wayland nativo)"),
        ],
        &c.engine,
    );
    let security = Combo::new(
        "Segurança",
        "",
        &[("auto", "Negociar automaticamente"), ("nla", "NLA (CredSSP)"), ("tls", "TLS"), ("rdp", "RDP padrão (antigo)")],
        &c.security,
    );
    let cert = Combo::new(
        "Certificados",
        "",
        &[
            ("ask", "Perguntar quando não for confiável"),
            ("tofu", "Confiar no primeiro acesso"),
            ("ignore", "Ignorar (inseguro)"),
        ],
        &c.cert_policy,
    );
    let admin = ui::switch("Sessão de console / administrativa", "", c.admin);
    sg.add(&engine.row);
    sg.add(&security.row);
    sg.add(&cert.row);
    sg.add(&admin);
    adv.add(&sg);

    let appg = ui::group("RemoteApp", "Abre só um programa em vez da área de trabalho inteira");
    let remote_app = ui::entry("Programa (alias ou caminho)", &c.remote_app);
    let remote_app_args = ui::entry("Argumentos do programa", &c.remote_app_args);
    appg.add(&remote_app);
    appg.add(&remote_app_args);
    adv.add(&appg);

    let xg = ui::group("Extras", "");
    let wol = ui::entry("Wake-on-LAN (endereço MAC)", &c.wol_mac);
    let extra = ui::entry("Argumentos extras do FreeRDP", &c.extra_args);
    xg.add(&wol);
    xg.add(&extra);
    adv.add(&xg);
    dialog.add(&adv);

    let w = Rc::new(Widgets {
        name,
        host,
        port,
        group,
        username,
        domain,
        password,
        save_password,
        gw,
        gw_host,
        gw_same,
        gw_user,
        gw_domain,
        gw_password,
        display_mode,
        monitor_checks: RefCell::new(Vec::new()),
        span,
        resolution,
        width,
        height,
        dynamic,
        smart,
        scale,
        bpp,
        codec,
        network,
        wallpaper,
        themes,
        fonts,
        aero,
        window_drag,
        menu_anims,
        reconnect,
        clipboard,
        clipboard_files,
        audio,
        microphone,
        webcam,
        transfer,
        home_drive,
        drives: RefCell::new(c.drives.clone()),
        drives_group,
        drive_rows: RefCell::new(Vec::new()),
        printers,
        smartcard,
        usb,
        grab_keyboard,
        kbd_layout,
        multitouch,
        mouse_relative,
        engine,
        security,
        cert,
        admin,
        remote_app,
        remote_app_args,
        wol,
        extra,
    });
    w.rebuild_drives();
    w.update_sensitivity();

    // Live sensitivity updates.
    {
        let wk = Rc::downgrade(&w);
        let refresh = move || {
            if let Some(w) = wk.upgrade() {
                w.update_sensitivity();
            }
        };
        let r = refresh.clone();
        w.display_mode.row.connect_selected_notify(move |_| r());
        let r = refresh.clone();
        w.resolution.row.connect_selected_notify(move |_| r());
        let r = refresh.clone();
        w.smart.connect_active_notify(move |_| r());
        let r = refresh.clone();
        w.clipboard.connect_active_notify(move |_| r());
        let r = refresh;
        w.gw_same.connect_active_notify(move |_| r());
    }

    // Add shared folder.
    {
        let wk = Rc::downgrade(&w);
        let dlg = dialog.clone();
        add_drive.connect_clicked(move |_| {
            let wk = wk.clone();
            let dlg = dlg.clone();
            glib::spawn_future_local(async move {
                let chooser = gtk::FileDialog::builder().title("Escolher pasta para compartilhar").modal(true).build();
                let root = dlg.root().and_downcast::<gtk::Window>();
                if let Ok(folder) = chooser.select_folder_future(root.as_ref()).await {
                    if let (Some(path), Some(w)) = (folder.path(), wk.upgrade()) {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "Pasta".into());
                        w.drives.borrow_mut().push(SharedFolder { name, path: path.to_string_lossy().into_owned() });
                        w.rebuild_drives();
                    }
                }
            });
        });
    }

    // Load stored passwords.
    {
        let wk = Rc::downgrade(&w);
        let id = conn.id.clone();
        glib::spawn_future_local(async move {
            let p = secrets::lookup(&id, secrets::KIND_PASSWORD).await;
            let g = secrets::lookup(&id, secrets::KIND_GATEWAY).await;
            if let Some(w) = wk.upgrade() {
                w.password.set_text(&p);
                w.gw_password.set_text(&g);
            }
        });
    }

    // Detect monitors (runs the FreeRDP client with /monitor-list).
    {
        let wk = Rc::downgrade(&w);
        let selected = conn.monitors.clone();
        let engine = Engine::resolve(&conn, &store.prefs());
        glib::spawn_future_local(async move {
            let monitors = gio::spawn_blocking(move || session::list_monitors(engine)).await.unwrap_or_default();
            let Some(w) = wk.upgrade() else { return };
            if monitors.is_empty() {
                mg.set_description(Some("Não foi possível detectar os monitores."));
                return;
            }
            mg.set_description(Some("Usado no modo “monitores escolhidos”"));
            for m in monitors {
                let check = gtk::CheckButton::builder().active(selected.contains(&m.index)).build();
                let title = if m.name.is_empty() {
                    format!("Monitor {}", m.index + 1)
                } else {
                    format!("Monitor {} — {}", m.index + 1, m.name)
                };
                let row = adw::ActionRow::builder()
                    .title(title)
                    .subtitle(format!(
                        "{} × {} em ({}, {}){}",
                        m.width,
                        m.height,
                        m.x,
                        m.y,
                        if m.primary { " · principal" } else { "" }
                    ))
                    .activatable_widget(&check)
                    .build();
                row.add_prefix(&check);
                mg.add(&row);
                w.monitor_checks.borrow_mut().push((m.index, check));
            }
            w.update_sensitivity();
        });
    }

    // Save on close.
    {
        let base = conn.clone();
        let w = w.clone();
        dialog.connect_closed(move |_| {
            let c = w.collect(&base);
            if c.host.is_empty() {
                return;
            }
            let pw = w.password.text().to_string();
            let gpw = w.gw_password.text().to_string();
            let id = c.id.clone();
            let label = format!("CapivaRDP: {}", c.display_name());
            let save = c.save_password;
            let gw_sep = c.gateway_enabled && !c.gateway_same_credentials;
            glib::spawn_future_local(async move {
                let pw = if save { pw } else { String::new() };
                let gpw = if save && gw_sep { gpw } else { String::new() };
                secrets::store(&id, secrets::KIND_PASSWORD, &label, &pw).await;
                secrets::store(&id, secrets::KIND_GATEWAY, &format!("{label} (gateway)"), &gpw).await;
            });
            on_save(c);
        });
    }

    dialog.present(Some(parent));
    if is_new {
        w.host.grab_focus();
    }
}
