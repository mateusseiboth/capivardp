// SPDX-License-Identifier: GPL-3.0-or-later
//! Small widget helpers.

use adw::prelude::*;

/// A combo row backed by `(key, label)` pairs.
pub struct Combo {
    pub row: adw::ComboRow,
    keys: Vec<String>,
}

impl Combo {
    pub fn new(title: &str, subtitle: &str, items: &[(&str, &str)], current: &str) -> Self {
        let labels: Vec<&str> = items.iter().map(|(_, l)| *l).collect();
        let model = gtk::StringList::new(&labels);
        let keys: Vec<String> = items.iter().map(|(k, _)| k.to_string()).collect();
        let selected = keys.iter().position(|k| k == current).unwrap_or(0) as u32;
        let row = adw::ComboRow::builder().title(title).model(&model).selected(selected).build();
        if !subtitle.is_empty() {
            row.set_subtitle(subtitle);
        }
        Combo { row, keys }
    }

    pub fn key(&self) -> String {
        self.keys.get(self.row.selected() as usize).cloned().unwrap_or_default()
    }
}

pub fn switch(title: &str, subtitle: &str, active: bool) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).active(active).build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row
}

pub fn entry(title: &str, text: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).text(text).build()
}

pub fn group(title: &str, description: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    if !description.is_empty() {
        g.set_description(Some(description));
    }
    g
}

pub fn page(title: &str, icon: &str) -> adw::PreferencesPage {
    adw::PreferencesPage::builder().title(title).icon_name(icon).build()
}

pub fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .build();
    b.add_css_class("flat");
    b
}

pub const CSS: &str = r#"
.drop-overlay {
    background-color: alpha(var(--accent-bg-color), 0.18);
    border: 3px dashed var(--accent-color);
    border-radius: 18px;
    margin: 12px;
}
.drop-overlay .title-1 { color: var(--accent-color); }
.session-row-active image.status-dot { color: var(--success-color); }
.cert-details {
    font-family: monospace;
    font-size: 0.9em;
    padding: 12px;
    border-radius: 12px;
    background-color: alpha(currentColor, 0.06);
}
.drop-row-hover { background-color: alpha(var(--accent-bg-color), 0.25); }
"#;
