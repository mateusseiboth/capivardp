// SPDX-License-Identifier: GPL-3.0-or-later
//! Password storage. `oo7` uses the Secret portal (file keyring) inside
//! Flatpak and the Secret Service D-Bus API on the host.

use std::collections::HashMap;

pub const KIND_PASSWORD: &str = "password";
pub const KIND_GATEWAY: &str = "gateway";

fn attrs<'a>(conn_id: &'a str, kind: &'a str) -> HashMap<&'a str, &'a str> {
    HashMap::from([("app", "capivardp"), ("connection", conn_id), ("kind", kind)])
}

async fn keyring() -> Option<oo7::Keyring> {
    match oo7::Keyring::new().await {
        Ok(k) => Some(k),
        Err(e) => {
            eprintln!("capivardp: chaveiro indisponível: {e}");
            None
        }
    }
}

pub async fn store(conn_id: &str, kind: &str, label: &str, secret: &str) {
    let Some(k) = keyring().await else { return };
    let a = attrs(conn_id, kind);
    if secret.is_empty() {
        let _ = k.delete(&a).await;
        return;
    }
    if let Err(e) = k.create_item(label, &a, secret, true).await {
        eprintln!("capivardp: falha ao salvar senha: {e}");
    }
}

pub async fn lookup(conn_id: &str, kind: &str) -> String {
    let Some(k) = keyring().await else {
        return String::new();
    };
    let _ = k.unlock().await;
    let items = match k.search_items(&attrs(conn_id, kind)).await {
        Ok(items) => items,
        Err(e) => {
            eprintln!("capivardp: falha ao buscar senha: {e}");
            return String::new();
        }
    };
    for item in items {
        if let Ok(secret) = item.secret().await {
            return String::from_utf8_lossy(secret.as_bytes()).into_owned();
        }
    }
    String::new()
}

pub async fn delete(conn_id: &str) {
    let Some(k) = keyring().await else { return };
    for kind in [KIND_PASSWORD, KIND_GATEWAY] {
        let _ = k.delete(&attrs(conn_id, kind)).await;
    }
}
