// SPDX-License-Identifier: GPL-3.0-or-later
//! Application preferences dialog.

use std::rc::Rc;
use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;

use crate::model::Store;
use crate::rdp::Engine;
use crate::ui::{self, Combo};

pub fn open(parent: &impl IsA<gtk::Widget>, store: &Store) {
    let prefs = store.prefs();
    let dialog = adw::PreferencesDialog::new();
    dialog.set_title("Preferências");

    let page = ui::page("Geral", "preferences-system-symbolic");

    let eg = ui::group(
        "Motor de exibição",
        "Pode ser trocado por conexão em Avançado. Multimonitor e RemoteApp sempre abrem em janela separada.",
    );
    let sdl_ok = Engine::Sdl.binary().is_some();
    let engine = Combo::new(
        "Motor padrão",
        if sdl_ok { "" } else { "Cliente SDL não encontrado" },
        &[
            ("embedded", "Na janela do CapivaRDP (recomendado)"),
            ("x11", "Janela X11 separada (XWayland)"),
            ("sdl", "Janela SDL3 separada (Wayland nativo)"),
        ],
        &prefs.engine,
    );
    eg.add(&engine.row);
    page.add(&eg);

    let tg = ui::group("Transferência de arquivos", "");
    let transfer_dir = Rc::new(RefCell::new(prefs.transfer_dir.clone()));
    let dir_row = adw::ActionRow::builder()
        .title("Pasta de transferência")
        .subtitle(&prefs.transfer_dir)
        .build();
    let pick = ui::icon_button("folder-open-symbolic", "Escolher pasta");
    dir_row.add_suffix(&pick);
    dir_row.set_activatable_widget(Some(&pick));
    let clip = ui::switch(
        "Copiar para a área de transferência ao soltar",
        "Depois de soltar arquivos, é só dar Ctrl+V na máquina remota",
        prefs.copy_to_clipboard_on_drop,
    );
    tg.add(&dir_row);
    tg.add(&clip);
    page.add(&tg);

    let wg = ui::group("Janela", "");
    let hide = ui::switch("Minimizar ao conectar", "", prefs.hide_on_connect);
    wg.add(&hide);
    page.add(&wg);

    dialog.add(&page);

    {
        let td = transfer_dir.clone();
        let row = dir_row.clone();
        let dlg = dialog.clone();
        pick.connect_clicked(move |_| {
            let td = td.clone();
            let row = row.clone();
            let root = dlg.root().and_downcast::<gtk::Window>();
            glib::spawn_future_local(async move {
                let chooser = gtk::FileDialog::builder().title("Pasta de transferência").modal(true).build();
                if let Ok(f) = chooser.select_folder_future(root.as_ref()).await {
                    if let Some(p) = f.path() {
                        let s = p.to_string_lossy().into_owned();
                        row.set_subtitle(&s);
                        *td.borrow_mut() = s;
                    }
                }
            });
        });
    }

    let store = store.clone();
    dialog.connect_closed(move |_| {
        let mut p = store.prefs();
        p.engine = engine.key();
        p.transfer_dir = transfer_dir.borrow().clone();
        p.copy_to_clipboard_on_drop = clip.is_active();
        p.hide_on_connect = hide.is_active();
        store.set_prefs(p);
    });
    dialog.present(Some(parent));
}
