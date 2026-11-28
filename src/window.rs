// SPDX-License-Identifier: GPL-3.0-or-later
//! Main window.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::dialogs;
use crate::editor;
use crate::model::{Connection, Store};
use crate::prefs;
use crate::rdp::{self, Credentials, Engine, ExitKind};
use crate::rdpfile;
use crate::secrets;
use crate::session::{Event, Session, State};
use crate::transfer;
use crate::ui;
use crate::APP_ID;

struct SessionEntry {
    session: Session,
    row: adw::ActionRow,
    status: gtk::Stack,
    _hold: gio::ApplicationHoldGuard,
}

pub struct Window {
    pub win: adw::ApplicationWindow,
    app: adw::Application,
    store: Store,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    page: adw::PreferencesPage,
    sessions_group: adw::PreferencesGroup,
    sessions: RefCell<Vec<SessionEntry>>,
    conn_groups: RefCell<Vec<adw::PreferencesGroup>>,
    search_bar: gtk::SearchBar,
    filter: RefCell<String>,
    drop_overlay: gtk::Revealer,
}

impl Window {
    pub fn new(app: &adw::Application) -> Rc<Self> {
        let store = Store::load();

        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("CapivaRDP")
            .icon_name(APP_ID)
            .default_width(820)
            .default_height(680)
            .width_request(360)
            .height_request(400)
            .build();

        // ---- Header ----
        let header = adw::HeaderBar::new();
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.set_tooltip_text(Some("Nova conexão (Ctrl+N)"));
        add.set_action_name(Some("win.new"));
        header.pack_start(&add);

        let menu = gio::Menu::new();
        let sec1 = gio::Menu::new();
        sec1.append(Some("Importar arquivo .rdp…"), Some("win.import"));
        sec1.append(Some("Abrir pasta de transferência"), Some("win.open-transfer"));
        menu.append_section(None, &sec1);
        let sec2 = gio::Menu::new();
        sec2.append(Some("Preferências"), Some("win.prefs"));
        sec2.append(Some("Sobre o CapivaRDP"), Some("win.about"));
        menu.append_section(None, &sec2);
        let menu_btn = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text("Menu principal")
            .build();
        header.pack_end(&menu_btn);

        let search_btn = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("Buscar (Ctrl+F)")
            .build();
        header.pack_end(&search_btn);

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Buscar conexões")
            .hexpand(true)
            .build();
        let clamp = adw::Clamp::builder().maximum_size(500).child(&search_entry).build();
        let search_bar = gtk::SearchBar::builder().child(&clamp).build();
        search_bar.connect_entry(&search_entry);
        search_bar.set_key_capture_widget(Some(&win));
        search_btn
            .bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .build();

        // ---- Content ----
        let page = adw::PreferencesPage::new();

        let quick_group = ui::group("", "");
        let quick = adw::EntryRow::builder()
            .title("Conexão rápida — usuário@host:porta")
            .show_apply_button(true)
            .build();
        quick.add_prefix(&gtk::Image::from_icon_name("network-transmit-receive-symbolic"));
        quick_group.add(&quick);
        page.add(&quick_group);

        let sessions_group = ui::group(
            "Sessões ativas",
            "Arraste arquivos para esta janela para enviá-los às sessões",
        );
        sessions_group.set_visible(false);
        page.add(&sessions_group);

        // Empty state
        let empty = adw::StatusPage::builder()
            .icon_name(APP_ID)
            .title("Bem-vindo ao CapivaRDP")
            .description("Adicione um servidor RDP para começar, ou digite um endereço para uma conexão rápida.")
            .vexpand(true)
            .build();
        let empty_box = gtk::Box::new(gtk::Orientation::Vertical, 18);
        let empty_quick = gtk::Entry::builder()
            .placeholder_text("usuário@servidor:porta")
            .primary_icon_name("network-transmit-receive-symbolic")
            .build();
        let empty_list = gtk::ListBox::new();
        empty_list.add_css_class("boxed-list");
        let empty_btns = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        let new_btn = gtk::Button::builder().label("Nova conexão").action_name("win.new").build();
        new_btn.add_css_class("pill");
        new_btn.add_css_class("suggested-action");
        let imp_btn = gtk::Button::builder().label("Importar .rdp").action_name("win.import").build();
        imp_btn.add_css_class("pill");
        empty_btns.append(&new_btn);
        empty_btns.append(&imp_btn);
        empty_box.append(&empty_quick);
        empty_box.append(&empty_btns);
        let empty_clamp = adw::Clamp::builder().maximum_size(400).child(&empty_box).build();
        empty.set_child(Some(&empty_clamp));
        let _ = empty_list;

        let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
        stack.add_named(&empty, Some("empty"));
        stack.add_named(&page, Some("list"));

        // Drop overlay
        let drop_label = adw::StatusPage::builder()
            .icon_name("document-send-symbolic")
            .title("Solte para enviar")
            .description("Os arquivos vão para \\\\tsclient\\CapivaRDP e para a área de transferência")
            .build();
        drop_label.add_css_class("drop-overlay");
        drop_label.set_can_target(false);
        let drop_overlay = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .child(&drop_label)
            .can_target(false)
            .build();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&stack));
        overlay.add_overlay(&drop_overlay);

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&overlay));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&search_bar);
        toolbar.set_content(Some(&toasts));
        win.set_content(Some(&toolbar));

        let this = Rc::new(Window {
            win,
            app: app.clone(),
            store,
            toasts,
            stack,
            page,
            sessions_group,
            sessions: RefCell::new(Vec::new()),
            conn_groups: RefCell::new(Vec::new()),
            search_bar,
            filter: RefCell::new(String::new()),
            drop_overlay,
        });

        // Quick connect
        for widget in [quick.upcast_ref::<gtk::Widget>(), empty_quick.upcast_ref()] {
            let w = Rc::downgrade(&this);
            let handler = move |text: String| {
                if let Some(w) = w.upgrade() {
                    w.quick_connect(&text);
                }
            };
            if let Some(e) = widget.downcast_ref::<adw::EntryRow>() {
                let h = handler.clone();
                e.connect_apply(move |e| {
                    h(e.text().to_string());
                    e.set_text("");
                });
                e.connect_entry_activated(move |e| {
                    handler(e.text().to_string());
                    e.set_text("");
                });
            } else if let Some(e) = widget.downcast_ref::<gtk::Entry>() {
                e.connect_activate(move |e| {
                    handler(e.text().to_string());
                    e.set_text("");
                });
            }
        }

        // Search
        {
            let w = Rc::downgrade(&this);
            search_entry.connect_search_changed(move |e| {
                if let Some(w) = w.upgrade() {
                    *w.filter.borrow_mut() = e.text().to_lowercase();
                    w.rebuild();
                }
            });
        }

        this.setup_actions();
        this.setup_drop(&toolbar);
        this.setup_close();
        this.rebuild();
        this
    }

    // ------------------------------------------------------------------
    // Actions

    fn setup_actions(self: &Rc<Self>) {
        let add = |name: &str, f: Box<dyn Fn(&Rc<Self>)>| {
            let action = gio::SimpleAction::new(name, None);
            let w = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(w) = w.upgrade() {
                    f(&w);
                }
            });
            self.win.add_action(&action);
        };
        add("new", Box::new(|w| w.edit(Connection::default(), true)));
        add("import", Box::new(|w| w.import_rdp()));
        add("prefs", Box::new(|w| prefs::open(&w.win, &w.store)));
        add("about", Box::new(|w| w.about()));
        add("find", Box::new(|w| w.search_bar.set_search_mode(true)));
        add("open-transfer", Box::new(|w| w.open_transfer_dir()));

        let add_id = |name: &str, f: Box<dyn Fn(&Rc<Self>, Connection)>| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let w = Rc::downgrade(self);
            action.connect_activate(move |_, param| {
                let Some(w) = w.upgrade() else { return };
                let Some(id) = param.and_then(|p| p.str().map(str::to_owned)) else { return };
                if let Some(conn) = w.store.get(&id) {
                    f(&w, conn);
                }
            });
            self.win.add_action(&action);
        };
        add_id("connect", Box::new(|w, c| w.connect(c)));
        add_id("edit", Box::new(|w, c| w.edit(c, false)));
        add_id("duplicate", Box::new(|w, c| w.duplicate(c)));
        add_id("export", Box::new(|w, c| w.export_rdp(c)));
        add_id("delete", Box::new(|w, c| w.delete(c)));

        self.app.set_accels_for_action("win.new", &["<Control>n"]);
        self.app.set_accels_for_action("win.import", &["<Control>o"]);
        self.app.set_accels_for_action("win.find", &["<Control>f"]);
        self.app.set_accels_for_action("win.prefs", &["<Control>comma"]);
        self.app.set_accels_for_action("window.close", &["<Control>w"]);
    }

    fn setup_close(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.win.connect_close_request(move |win| {
            let Some(w) = w.upgrade() else { return glib::Propagation::Proceed };
            if w.sessions.borrow().is_empty() {
                glib::Propagation::Proceed
            } else {
                // Keep running in the background so session prompts still work.
                win.set_visible(false);
                glib::Propagation::Stop
            }
        });
    }

    pub fn present(&self) {
        self.win.set_visible(true);
        self.win.present();
    }

    pub fn toast(&self, text: &str) {
        let t = adw::Toast::new(text);
        t.set_use_markup(false);
        self.toasts.add_toast(t);
    }

    // ------------------------------------------------------------------
    // Connection list

    fn rebuild(self: &Rc<Self>) {
        for g in self.conn_groups.borrow_mut().drain(..) {
            self.page.remove(&g);
        }
        let all = self.store.connections();
        let has_sessions = !self.sessions.borrow().is_empty();
        self.stack
            .set_visible_child_name(if all.is_empty() && !has_sessions { "empty" } else { "list" });

        let filter = self.filter.borrow().clone();
        let mut groups: BTreeMap<String, Vec<Connection>> = BTreeMap::new();
        for c in all {
            if !filter.is_empty() {
                let hay = format!("{} {} {} {}", c.name, c.host, c.group, c.username).to_lowercase();
                if !hay.contains(&filter) {
                    continue;
                }
            }
            groups.entry(c.group.clone()).or_default().push(c);
        }

        if groups.is_empty() && !filter.is_empty() {
            let g = ui::group("", "Nenhuma conexão encontrada");
            self.page.add(&g);
            self.conn_groups.borrow_mut().push(g);
            return;
        }

        for (name, mut conns) in groups {
            conns.sort_by_key(|c| c.display_name().to_lowercase());
            let title = if name.is_empty() { "Conexões".to_string() } else { name };
            let g = ui::group(&title, "");
            for c in conns {
                g.add(&self.connection_row(&c));
            }
            self.page.add(&g);
            self.conn_groups.borrow_mut().push(g);
        }
    }

    fn connection_row(self: &Rc<Self>, c: &Connection) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(c.display_name())
            .subtitle(c.subtitle())
            .use_markup(false)
            .activatable(true)
            .build();
        let icon = if !c.remote_app.is_empty() {
            "application-x-executable-symbolic"
        } else if matches!(c.display_mode.as_str(), "multimon" | "monitors") {
            "video-joined-displays-symbolic"
        } else {
            "computer-symbolic"
        };
        row.add_prefix(&gtk::Image::from_icon_name(icon));

        if self.session_for(&c.id).is_some() {
            let badge = gtk::Label::new(Some("Conectada"));
            badge.add_css_class("success");
            badge.add_css_class("caption-heading");
            row.add_suffix(&badge);
        }

        let connect = ui::icon_button("media-playback-start-symbolic", "Conectar");
        connect.set_action_name(Some("win.connect"));
        connect.set_action_target_value(Some(&c.id.to_variant()));
        row.add_suffix(&connect);

        let menu = gio::Menu::new();
        let item = |label: &str, action: &str| {
            let it = gio::MenuItem::new(Some(label), None);
            it.set_action_and_target_value(Some(action), Some(&c.id.to_variant()));
            it
        };
        let s1 = gio::Menu::new();
        s1.append_item(&item("Editar", "win.edit"));
        s1.append_item(&item("Duplicar", "win.duplicate"));
        s1.append_item(&item("Exportar como .rdp…", "win.export"));
        menu.append_section(None, &s1);
        let s2 = gio::Menu::new();
        s2.append_item(&item("Excluir", "win.delete"));
        menu.append_section(None, &s2);
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&menu)
            .valign(gtk::Align::Center)
            .tooltip_text("Mais opções")
            .build();
        more.add_css_class("flat");
        row.add_suffix(&more);

        let w = Rc::downgrade(self);
        let id = c.id.clone();
        row.connect_activated(move |_| {
            if let Some(w) = w.upgrade() {
                if let Some(c) = w.store.get(&id) {
                    w.connect(c);
                }
            }
        });
        row
    }

    fn edit(self: &Rc<Self>, conn: Connection, is_new: bool) {
        let w = Rc::downgrade(self);
        editor::open(&self.win, &self.store, conn, is_new, move |c| {
            if let Some(w) = w.upgrade() {
                w.store.upsert(c);
                w.rebuild();
            }
        });
    }

    fn duplicate(self: &Rc<Self>, conn: Connection) {
        let mut copy = conn.clone();
        copy.id = Connection::default().id;
        copy.name = format!("{} (cópia)", conn.display_name());
        copy.last_used = 0;
        let (old, new) = (conn.id.clone(), copy.id.clone());
        let label = format!("CapivaRDP: {}", copy.display_name());
        glib::spawn_future_local(async move {
            for kind in [secrets::KIND_PASSWORD, secrets::KIND_GATEWAY] {
                let p = secrets::lookup(&old, kind).await;
                if !p.is_empty() {
                    secrets::store(&new, kind, &label, &p).await;
                }
            }
        });
        self.store.upsert(copy.clone());
        self.rebuild();
        self.edit(copy, false);
    }

    fn delete(self: &Rc<Self>, conn: Connection) {
        let dialog = adw::AlertDialog::new(
            Some("Excluir conexão?"),
            Some(&format!("“{}” e a senha salva serão removidas.", conn.display_name())),
        );
        dialog.add_responses(&[("cancel", "Cancelar"), ("delete", "Excluir")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let w = self.clone();
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&w.win)).await == "delete" {
                w.store.remove(&conn.id);
                secrets::delete(&conn.id).await;
                w.rebuild();
                w.toast(&format!("“{}” excluída", conn.display_name()));
            }
        });
    }

    fn quick_connect(self: &Rc<Self>, text: &str) {
        let Some(mut conn) = Connection::from_quick(text) else {
            self.toast("Endereço inválido");
            return;
        };
        if let Some(saved) = self
            .store
            .connections()
            .into_iter()
            .find(|c| c.host.eq_ignore_ascii_case(&conn.host) && c.port == conn.port)
        {
            self.connect(saved);
            return;
        }
        conn.name = conn.host.clone();
        conn.save_password = false;
        self.connect(conn.clone());

        let toast = adw::Toast::builder()
            .title(format!("Conectando a {}", conn.address()))
            .button_label("Salvar")
            .timeout(8)
            .build();
        let w = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                let mut c = conn.clone();
                c.save_password = true;
                w.edit(c, true);
            }
        });
        self.toasts.add_toast(toast);
    }

    // ------------------------------------------------------------------
    // .rdp files

    fn import_rdp(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Arquivos RDP"));
        filter.add_pattern("*.rdp");
        filter.add_pattern("*.RDP");
        filter.add_mime_type("application/x-rdp");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let chooser = gtk::FileDialog::builder()
            .title("Importar arquivo .rdp")
            .filters(&filters)
            .modal(true)
            .build();
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(file) = chooser.open_future(Some(&w.win)).await {
                if let Some(conn) = w.load_rdp(&file).await {
                    w.edit(conn, true);
                }
            }
        });
    }

    async fn load_rdp(&self, file: &gio::File) -> Option<Connection> {
        match file.load_contents_future().await {
            Ok((bytes, _)) => {
                let name = file
                    .basename()
                    .and_then(|b| b.file_stem().map(|s| s.to_string_lossy().into_owned()))
                    .unwrap_or_default();
                let conn = rdpfile::parse(&bytes, &name);
                if conn.host.is_empty() {
                    self.toast("O arquivo não contém um endereço de servidor");
                    None
                } else {
                    Some(conn)
                }
            }
            Err(e) => {
                self.toast(&format!("Não foi possível ler o arquivo: {}", e.message()));
                None
            }
        }
    }

    /// Open a .rdp passed on the command line / from the file manager.
    pub fn open_file(self: &Rc<Self>, file: gio::File) {
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Some(mut conn) = w.load_rdp(&file).await {
                conn.save_password = false;
                w.connect(conn.clone());
                let toast = adw::Toast::builder()
                    .title(format!("Conectando a {}", conn.display_name()))
                    .button_label("Salvar")
                    .timeout(8)
                    .build();
                let wk = Rc::downgrade(&w);
                toast.connect_button_clicked(move |_| {
                    if let Some(w) = wk.upgrade() {
                        w.edit(conn.clone(), true);
                    }
                });
                w.toasts.add_toast(toast);
            }
        });
    }

    fn export_rdp(self: &Rc<Self>, conn: Connection) {
        let chooser = gtk::FileDialog::builder()
            .title("Exportar conexão")
            .initial_name(format!("{}.rdp", sanitize_filename(&conn.display_name())))
            .modal(true)
            .build();
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(file) = chooser.save_future(Some(&w.win)).await {
                let text = rdpfile::export(&conn);
                match file
                    .replace_contents_future(text.into_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION)
                    .await
                {
                    Ok(_) => w.toast("Conexão exportada"),
                    Err((_, e)) => w.toast(&format!("Falha ao exportar: {}", e.message())),
                }
            }
        });
    }

    // ------------------------------------------------------------------
    // Sessions

    fn session_for(&self, id: &str) -> Option<Session> {
        self.sessions.borrow().iter().find(|e| e.session.conn.id == id).map(|e| e.session.clone())
    }

    pub fn connect_by_name(self: &Rc<Self>, key: &str) {
        match self.store.find(key) {
            Some(c) => self.connect(c),
            None => match Connection::from_quick(key) {
                Some(_) => self.quick_connect(key),
                None => self.toast(&format!("Conexão “{key}” não encontrada")),
            },
        }
    }

    pub fn connect(self: &Rc<Self>, conn: Connection) {
        if self.session_for(&conn.id).is_some() {
            self.toast(&format!("“{}” já está conectada", conn.display_name()));
            return;
        }
        let w = self.clone();
        glib::spawn_future_local(async move { w.connect_async(conn).await });
    }

    async fn connect_async(self: Rc<Self>, conn: Connection) {
        let prefs = self.store.prefs();
        let engine = Engine::resolve(&conn, &prefs);
        if engine.binary().is_none() && Engine::X11.binary().is_none() {
            dialogs::error(&self.win, "FreeRDP não encontrado", "O cliente FreeRDP não está instalado neste ambiente.");
            return;
        }

        let mut creds = Credentials {
            username: conn.username.clone(),
            domain: conn.domain.clone(),
            gateway_username: conn.gateway_username.clone(),
            gateway_domain: conn.gateway_domain.clone(),
            ..Default::default()
        };
        if conn.save_password {
            creds.password = secrets::lookup(&conn.id, secrets::KIND_PASSWORD).await;
            if conn.gateway_enabled && !conn.gateway_same_credentials {
                creds.gateway_password = secrets::lookup(&conn.id, secrets::KIND_GATEWAY).await;
            }
        }

        if creds.password.is_empty() && !conn.smartcard {
            let heading = format!("Entrar em {}", conn.display_name());
            match dialogs::credentials(&self.win, &heading, "", &creds.username, &creds.domain, conn.save_password).await {
                Some(r) => self.apply_auth(&conn, &mut creds, r).await,
                None => return,
            }
        }

        if conn.gateway_enabled && !conn.gateway_same_credentials && creds.gateway_password.is_empty() {
            let heading = format!("Gateway {}", conn.gateway_host);
            match dialogs::credentials(
                &self.win,
                &heading,
                "Credenciais do RD Gateway",
                &creds.gateway_username,
                &creds.gateway_domain,
                conn.save_password,
            )
            .await
            {
                Some(r) => {
                    creds.gateway_username = r.username;
                    creds.gateway_domain = r.domain;
                    creds.gateway_password = r.password.clone();
                    if r.save && self.store.get(&conn.id).is_some() {
                        let label = format!("CapivaRDP: {} (gateway)", conn.display_name());
                        secrets::store(&conn.id, secrets::KIND_GATEWAY, &label, &r.password).await;
                    }
                }
                None => return,
            }
        }

        let transfer = conn.transfer_folder.then(|| PathBuf::from(&prefs.transfer_dir));
        let session = Session::new(conn.clone(), engine, transfer);
        self.store.touch(&conn.id);
        self.attach_session(&session);

        if let Err(e) = session.start(&creds) {
            self.detach_session(&session);
            dialogs::error(&self.win, "Não foi possível iniciar a sessão", &e);
            return;
        }
        // Keep credentials around for auto-retry with the same session.
        let creds = Rc::new(RefCell::new(creds));
        self.wire_session(&session, creds);

        if prefs.hide_on_connect {
            self.win.minimize();
        }
    }

    async fn apply_auth(&self, conn: &Connection, creds: &mut Credentials, r: dialogs::AuthResult) {
        creds.username = r.username.clone();
        creds.domain = r.domain.clone();
        creds.password = r.password.clone();
        // Persist the username / password for saved connections.
        if let Some(mut saved) = self.store.get(&conn.id) {
            let changed = saved.username != r.username || saved.domain != r.domain || saved.save_password != r.save;
            saved.username = r.username;
            saved.domain = r.domain;
            saved.save_password = r.save;
            if changed {
                self.store.upsert(saved.clone());
            }
            let label = format!("CapivaRDP: {}", saved.display_name());
            let pw = if r.save { r.password } else { String::new() };
            secrets::store(&conn.id, secrets::KIND_PASSWORD, &label, &pw).await;
        }
    }

    fn attach_session(self: &Rc<Self>, session: &Session) {
        let conn = &session.conn;
        let row = adw::ActionRow::builder()
            .title(conn.display_name())
            .subtitle("Conectando…")
            .use_markup(false)
            .build();

        let status = gtk::Stack::new();
        let spinner = adw::Spinner::new();
        status.add_named(&spinner, Some("busy"));
        let ok = gtk::Image::from_icon_name("network-wired-symbolic");
        ok.add_css_class("success");
        status.add_named(&ok, Some("ok"));
        let wait = gtk::Image::from_icon_name("dialog-password-symbolic");
        wait.add_css_class("warning");
        status.add_named(&wait, Some("wait"));
        status.set_visible_child_name("busy");
        row.add_prefix(&status);

        if session.transfer_dir.is_some() {
            let folder = ui::icon_button("folder-open-symbolic", "Abrir pasta de transferência");
            let w = Rc::downgrade(self);
            folder.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.open_transfer_dir();
                }
            });
            row.add_suffix(&folder);
        }
        let send = ui::icon_button("document-send-symbolic", "Enviar arquivos…");
        {
            let w = Rc::downgrade(self);
            send.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    w.pick_files_to_send();
                }
            });
        }
        row.add_suffix(&send);
        let log = ui::icon_button("utilities-terminal-symbolic", "Ver log");
        {
            let w = Rc::downgrade(self);
            let s = session.clone();
            log.connect_clicked(move |_| {
                if let Some(w) = w.upgrade() {
                    dialogs::show_log(&w.win, &s);
                }
            });
        }
        row.add_suffix(&log);
        let stop = ui::icon_button("window-close-symbolic", "Desconectar");
        {
            let s = session.clone();
            stop.connect_clicked(move |_| s.stop());
        }
        row.add_suffix(&stop);

        self.sessions_group.add(&row);
        self.sessions_group.set_visible(true);
        self.sessions.borrow_mut().push(SessionEntry {
            session: session.clone(),
            row,
            status,
            _hold: self.app.hold(),
        });
        self.rebuild();
    }

    fn detach_session(self: &Rc<Self>, session: &Session) {
        let entry = {
            let mut list = self.sessions.borrow_mut();
            let idx = list.iter().position(|e| &e.session == session);
            idx.map(|i| list.remove(i))
        };
        if let Some(e) = entry {
            self.sessions_group.remove(&e.row);
        }
        let empty = self.sessions.borrow().is_empty();
        self.sessions_group.set_visible(!empty);
        self.rebuild();
        if empty && !self.win.is_visible() {
            self.win.close();
        }
    }

    fn update_session_row(&self, session: &Session) {
        let list = self.sessions.borrow();
        let Some(e) = list.iter().find(|e| &e.session == session) else { return };
        let codec = match session.conn.codec.as_str() {
            "avc444" => " · H.264 AVC444",
            "avc420" => " · H.264 AVC420",
            "rfx" => " · RemoteFX",
            "progressive" => " · Progressive",
            _ => "",
        };
        let engine = if session.engine == Engine::Sdl { " · SDL" } else { "" };
        let (sub, icon) = match session.state() {
            State::Connecting => ("Conectando…".to_string(), "busy"),
            State::WaitingUser => ("Aguardando sua confirmação…".to_string(), "wait"),
            State::Connected => (format!("Conectado a {}{codec}{engine}", session.conn.address()), "ok"),
            State::Ended => ("Encerrada".to_string(), "wait"),
        };
        e.row.set_subtitle(&sub);
        e.status.set_visible_child_name(icon);
    }

    fn wire_session(self: &Rc<Self>, session: &Session, creds: Rc<RefCell<Credentials>>) {
        let weak: Weak<Self> = Rc::downgrade(self);
        session.connect_event(move |s, ev| {
            let Some(w) = weak.upgrade() else { return };
            match ev {
                Event::StateChanged => w.update_session_row(s),
                Event::Certificate { details, changed } => {
                    let s = s.clone();
                    let w2 = w.clone();
                    w.present();
                    glib::spawn_future_local(async move {
                        let reply = dialogs::certificate(&w2.win, &s.conn.address(), &details, changed).await;
                        s.answer(reply);
                    });
                }
                Event::Consent { text } => {
                    let s = s.clone();
                    let w2 = w.clone();
                    w.present();
                    glib::spawn_future_local(async move {
                        let reply = dialogs::consent(&w2.win, &text).await;
                        s.answer(reply);
                    });
                }
                Event::Exited { code, kind, message } => {
                    let s = s.clone();
                    let w2 = w.clone();
                    let creds = creds.clone();
                    match kind {
                        ExitKind::Auth => {
                            w.present();
                            glib::spawn_future_local(async move {
                                w2.retry_auth(&s, creds, &message).await;
                            });
                        }
                        ExitKind::Normal => {
                            w.detach_session(&s);
                            if code != 0 && code != 11 && code != 12 {
                                w.toast(&format!("{}: {}", s.conn.display_name(), message));
                            }
                        }
                        ExitKind::Error => {
                            w.detach_session(&s);
                            let toast = adw::Toast::builder()
                                .title(format!("{}: {}", s.conn.display_name(), message))
                                .button_label("Ver log")
                                .timeout(10)
                                .build();
                            toast.set_use_markup(false);
                            let wk = Rc::downgrade(&w);
                            toast.connect_button_clicked(move |_| {
                                if let Some(w) = wk.upgrade() {
                                    dialogs::show_log(&w.win, &s);
                                }
                            });
                            w.toasts.add_toast(toast);
                        }
                    }
                }
            }
        });
    }

    async fn retry_auth(self: Rc<Self>, session: &Session, creds: Rc<RefCell<Credentials>>, message: &str) {
        let (user, domain) = {
            let c = creds.borrow();
            (c.username.clone(), c.domain.clone())
        };
        let heading = format!("Entrar em {}", session.conn.display_name());
        let result = dialogs::credentials(&self.win, &heading, message, &user, &domain, session.conn.save_password).await;
        let Some(r) = result else {
            self.detach_session(session);
            return;
        };
        let mut c = creds.borrow().clone();
        self.apply_auth(&session.conn, &mut c, r).await;
        *creds.borrow_mut() = c.clone();
        if let Err(e) = session.start(&c) {
            self.detach_session(session);
            dialogs::error(&self.win, "Não foi possível iniciar a sessão", &e);
        }
    }

    // ------------------------------------------------------------------
    // File transfer

    fn transfer_dir(&self) -> PathBuf {
        PathBuf::from(self.store.prefs().transfer_dir)
    }

    fn open_transfer_dir(&self) {
        let dir = self.transfer_dir();
        let _ = std::fs::create_dir_all(&dir);
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&dir)));
        launcher.launch(Some(&self.win), gio::Cancellable::NONE, |_| {});
    }

    fn setup_drop(self: &Rc<Self>, target_widget: &impl IsA<gtk::Widget>) {
        let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        {
            let w = Rc::downgrade(self);
            target.connect_enter(move |_, _, _| {
                if let Some(w) = w.upgrade() {
                    w.drop_overlay.set_reveal_child(true);
                }
                gdk::DragAction::COPY
            });
        }
        {
            let w = Rc::downgrade(self);
            target.connect_leave(move |_| {
                if let Some(w) = w.upgrade() {
                    w.drop_overlay.set_reveal_child(false);
                }
            });
        }
        {
            let w = Rc::downgrade(self);
            target.connect_drop(move |_, value, _, _| {
                let Some(w) = w.upgrade() else { return false };
                w.drop_overlay.set_reveal_child(false);
                let Ok(list) = value.get::<gdk::FileList>() else { return false };
                let paths: Vec<PathBuf> = list.files().iter().filter_map(|f| f.path()).collect();
                if paths.is_empty() {
                    return false;
                }
                w.send_files(paths);
                true
            });
        }
        target_widget.add_controller(target);
    }

    fn pick_files_to_send(self: &Rc<Self>) {
        let chooser = gtk::FileDialog::builder().title("Enviar arquivos para a sessão").modal(true).build();
        let w = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(files) = chooser.open_multiple_future(Some(&w.win)).await {
                let paths: Vec<PathBuf> = (0..files.n_items())
                    .filter_map(|i| files.item(i).and_downcast::<gio::File>())
                    .filter_map(|f| f.path())
                    .collect();
                if !paths.is_empty() {
                    w.send_files(paths);
                }
            }
        });
    }

    /// Copy files to the transfer folder and put them on the clipboard.
    fn send_files(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let dir = self.transfer_dir();
        let prefs = self.store.prefs();
        let count = paths.len();
        let w = self.clone();
        glib::spawn_future_local(async move {
            let d = dir.clone();
            let result = gio::spawn_blocking(move || transfer::copy_into(&paths, &d)).await;
            let copied = match result {
                Ok(Ok(c)) => c,
                Ok(Err(e)) => {
                    w.toast(&format!("Falha ao copiar arquivos: {e}"));
                    return;
                }
                Err(_) => return,
            };
            if prefs.copy_to_clipboard_on_drop {
                let files: Vec<gio::File> = copied.iter().map(gio::File::for_path).collect();
                let list = gdk::FileList::from_array(&files);
                let provider = gdk::ContentProvider::for_value(&list.to_value());
                let _ = w.win.clipboard().set_content(Some(&provider));
            }
            let any_session = !w.sessions.borrow().is_empty();
            let what = if count == 1 { "1 item enviado".to_string() } else { format!("{count} itens enviados") };
            let msg = if any_session {
                format!("{what} para \\\\tsclient\\{} — ou cole com Ctrl+V na sessão", rdp::TRANSFER_DRIVE_NAME)
            } else {
                format!("{what} para a pasta de transferência")
            };
            let toast = adw::Toast::builder().title(msg).button_label("Abrir pasta").timeout(6).build();
            toast.set_use_markup(false);
            let wk = Rc::downgrade(&w);
            toast.connect_button_clicked(move |_| {
                if let Some(w) = wk.upgrade() {
                    w.open_transfer_dir();
                }
            });
            w.toasts.add_toast(toast);
        });
    }

    // ------------------------------------------------------------------

    fn about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("CapivaRDP")
            .application_icon(APP_ID)
            .developer_name("Mateus Seiboth")
            .version(env!("CARGO_PKG_VERSION"))
            .comments(
                "Cliente de Área de Trabalho Remota para GNOME com H.264, múltiplos monitores, \
                 áudio, microfone, pastas compartilhadas e transferência de arquivos.",
            )
            .license_type(gtk::License::Gpl30)
            .build();
        about.add_credit_section(Some("Construído sobre"), &["FreeRDP https://www.freerdp.com", "GTK & libadwaita https://gtk.org"]);
        about.present(Some(&self.win));
    }
}

fn sanitize_filename(s: &str) -> String {
    s.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect()
}
