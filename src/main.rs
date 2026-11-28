// SPDX-License-Identifier: GPL-3.0-or-later
//! CapivaRDP — a GNOME RDP client built on FreeRDP.

mod dialogs;
mod editor;
mod embedded;
mod model;
mod prefs;
mod rdp;
mod rdpfile;
mod secrets;
mod session;
mod transfer;
mod ui;
mod view;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

pub const APP_ID: &str = "io.github.mateusseiboth.CapivaRDP";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    app.add_main_option(
        "connect",
        glib::Char::from(b'c'),
        glib::OptionFlags::NONE,
        glib::OptionArg::String,
        "Conecta a uma conexão salva (nome, host ou id) ou endereço",
        Some("CONEXÃO"),
    );

    let window: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::new(RefCell::new(None));

    app.connect_startup(|app| {
        let provider = gtk::CssProvider::new();
        provider.load_from_string(ui::CSS);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let quit = gio::SimpleAction::new("quit", None);
        let a = app.clone();
        quit.connect_activate(move |_, _| a.quit());
        app.add_action(&quit);
        app.set_accels_for_action("app.quit", &["<Control>q"]);
    });

    let get_window = {
        let window = window.clone();
        move |app: &adw::Application| -> Rc<window::Window> {
            let mut slot = window.borrow_mut();
            if let Some(w) = slot.as_ref() {
                // The window may have been destroyed after a close.
                if w.win.application().is_some() {
                    return w.clone();
                }
            }
            let w = window::Window::new(app);
            *slot = Some(w.clone());
            w
        }
    };

    {
        let get_window = get_window.clone();
        app.connect_activate(move |app| get_window(app).present());
    }

    app.connect_command_line(move |app, cmdline| {
        let w = get_window(app);
        let options = cmdline.options_dict();
        let connect: Option<String> = options.lookup("connect").ok().flatten();
        let files: Vec<gio::File> = cmdline
            .arguments()
            .iter()
            .skip(1)
            .map(|a| cmdline.create_file_for_arg(a))
            .collect();

        if connect.is_none() && files.is_empty() {
            w.present();
        }
        if let Some(key) = connect {
            w.connect_by_name(&key);
        }
        for f in files {
            w.present();
            w.open_file(f);
        }
        glib::ExitCode::SUCCESS
    });

    app.run()
}
