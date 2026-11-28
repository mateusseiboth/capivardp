// SPDX-License-Identifier: GPL-3.0-or-later
//! Modal dialogs: certificate trust, consent, credentials, log viewer.

use adw::prelude::*;

use crate::session::Session;

/// Ask whether to trust a server certificate. Returns "Y" (always),
/// "T" (this session only) or "N".
pub async fn certificate(parent: &impl IsA<gtk::Widget>, host: &str, details: &str, changed: bool) -> &'static str {
    let (heading, body) = if changed {
        (
            "O certificado do servidor mudou",
            format!(
                "O certificado apresentado por <b>{}</b> é diferente do que foi salvo anteriormente. \
                 Isso pode ser uma renovação legítima — ou alguém interceptando a conexão.",
                glib_escape(host)
            ),
        )
    } else {
        (
            "Confiar neste servidor?",
            format!(
                "Não foi possível verificar a identidade de <b>{}</b>. Confira a impressão digital \
                 com o administrador se não tiver certeza.",
                glib_escape(host)
            ),
        )
    };
    let dialog = adw::AlertDialog::new(Some(heading), None);
    dialog.set_body_use_markup(true);
    dialog.set_body(&body);

    if !details.is_empty() {
        let label = gtk::Label::builder()
            .label(details)
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .build();
        label.add_css_class("cert-details");
        let scroller = gtk::ScrolledWindow::builder()
            .child(&label)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(260)
            .build();
        dialog.set_extra_child(Some(&scroller));
    }

    dialog.add_responses(&[("N", "Rejeitar"), ("T", "Só desta vez"), ("Y", "Confiar sempre")]);
    dialog.set_response_appearance("N", adw::ResponseAppearance::Destructive);
    dialog.set_response_appearance("Y", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("N");
    dialog.set_default_response(Some(if changed { "N" } else { "Y" }));

    match dialog.choose_future(Some(parent)).await.as_str() {
        "Y" => "Y",
        "T" => "T",
        _ => "N",
    }
}

pub async fn consent(parent: &impl IsA<gtk::Widget>, text: &str) -> &'static str {
    let dialog = adw::AlertDialog::new(Some("Aviso do servidor"), Some(text));
    dialog.add_responses(&[("N", "Recusar"), ("Y", "Concordo")]);
    dialog.set_response_appearance("Y", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("N");
    dialog.set_default_response(Some("Y"));
    if dialog.choose_future(Some(parent)).await == "Y" { "Y" } else { "N" }
}

pub struct AuthResult {
    pub username: String,
    pub domain: String,
    pub password: String,
    pub save: bool,
}

/// Ask for credentials. `None` means cancelled.
pub async fn credentials(
    parent: &impl IsA<gtk::Widget>,
    heading: &str,
    message: &str,
    username: &str,
    domain: &str,
    save_default: bool,
) -> Option<AuthResult> {
    let dialog = adw::AlertDialog::new(Some(heading), if message.is_empty() { None } else { Some(message) });

    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let user = adw::EntryRow::builder().title("Usuário").text(username).build();
    let dom = adw::EntryRow::builder().title("Domínio (opcional)").text(domain).build();
    let pass = adw::PasswordEntryRow::builder().title("Senha").build();
    let save = adw::SwitchRow::builder().title("Lembrar senha").active(save_default).build();
    list.append(&user);
    list.append(&dom);
    list.append(&pass);
    list.append(&save);
    dialog.set_extra_child(Some(&list));

    dialog.add_responses(&[("cancel", "Cancelar"), ("ok", "Conectar")]);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");

    // Enter confirms (activates the default response).
    user.set_activates_default(true);
    dom.set_activates_default(true);
    pass.set_activates_default(true);
    if username.is_empty() {
        user.grab_focus();
    } else {
        pass.grab_focus();
    }

    if dialog.choose_future(Some(parent)).await != "ok" {
        return None;
    }
    // Accept "DOMAIN\user" in the user field.
    let (mut u, mut d) = (user.text().to_string(), dom.text().to_string());
    if let Some((dd, uu)) = u.clone().split_once('\\') {
        d = dd.into();
        u = uu.into();
    }
    Some(AuthResult {
        username: u.trim().into(),
        domain: d.trim().into(),
        password: pass.text().to_string(),
        save: save.is_active(),
    })
}

pub fn show_log(parent: &impl IsA<gtk::Widget>, session: &Session) {
    let buffer = gtk::TextBuffer::new(None);
    buffer.set_text(&session.log());
    let view = gtk::TextView::builder()
        .buffer(&buffer)
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    let scroller = gtk::ScrolledWindow::builder().child(&view).vexpand(true).build();

    let header = adw::HeaderBar::new();
    let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
    copy.set_tooltip_text(Some("Copiar log"));
    {
        let buffer = buffer.clone();
        copy.connect_clicked(move |b| {
            let (s, e) = buffer.bounds();
            b.clipboard().set_text(&buffer.text(&s, &e, false));
        });
    }
    header.pack_start(&copy);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&scroller));

    let dialog = adw::Dialog::builder()
        .title(format!("Log — {}", session.conn.display_name()))
        .content_width(760)
        .content_height(520)
        .child(&toolbar)
        .build();
    dialog.present(Some(parent));

    // Scroll to the end once laid out.
    glib_idle(move || {
        let mut end = buffer.end_iter();
        view.scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
    });
}

pub fn error(parent: &impl IsA<gtk::Widget>, heading: &str, body: &str) {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_response("ok", "OK");
    dialog.present(Some(parent));
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

fn glib_idle<F: FnOnce() + 'static>(f: F) {
    gtk::glib::idle_add_local_once(f);
}
