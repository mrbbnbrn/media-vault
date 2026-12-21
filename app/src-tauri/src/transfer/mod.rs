//! Wi-Fi transfer with the phone (the hidden vault in Baro Alarm).
//!
//! - `mvtp`: the shared protocol (MVTP/1, claude/transfer-protocol.md), with its test vectors.
//! - `store`: what is remembered inside the vault (identity, paired phones, landing folder).
//! - `items`: the library side (what to offer, answering, recording received items).
//! - `server`: listening, pairing, the handshake; `conn`: one connected phone.

pub mod conn;
pub mod items;
pub mod mvtp;
pub mod playable;
pub mod server;
pub mod store;
#[cfg(test)]
mod tests_e2e;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use tauri::{AppHandle, Emitter};

use crate::session::Session;
use crate::{Shared, sess};

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Called once at startup.
pub fn set_app(app: AppHandle) {
    let _ = APP.set(app);
}

/// A vault was unlocked: the transfer starts (it listens only once a phone is paired).
pub fn start(inner: &Shared, s: Arc<Session>) {
    let weak = Arc::downgrade(inner);
    server::on_unlock(
        s,
        server::Hooks {
            emit: Box::new(|name, v| {
                if let Some(app) = APP.get() {
                    let _ = app.emit(name, v);
                }
            }),
            keep_awake: Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.activity.lock().unwrap_or_else(|e| e.into_inner()).playing(Instant::now());
                }
            }),
            playable: Box::new(playable::make_copies_with),
        },
        server::Ports::default(),
    );
}

/// After a crash or a power cut: files that had come from the phone since the
/// last save are in the vault, but not in the library. Their notes put them
/// back where they were; nobody is asked anything.
pub(crate) fn bring_back(s: &Arc<Session>) {
    let found = (|| -> Result<Vec<i64>, String> {
        let texts = s.vault().unread_notes().map_err(|e| crate::session::log_error(&e))?;
        let notes: Vec<items::Note> = texts.iter().filter_map(|t| serde_json::from_slice(t).ok()).collect();
        if notes.is_empty() {
            return Ok(Vec::new());
        }
        // Read once: of the very last one, only a part may have reached the drive (it stays for "Recovered").
        let noted: HashMap<&str, &str> = notes.iter().map(items::Note::about).collect();
        let mut lost = HashSet::new();
        for id in crate::strays::unused(s)? {
            let hex = id.to_hex();
            let Some(sha) = noted.get(hex.as_str()) else { continue };
            if matches!(crate::strays::read_whole(s, &id, &|| s.is_closed()), Ok(Some((_, ours, _))) if ours.eq_ignore_ascii_case(sha)) {
                lost.insert(hex);
            }
        }
        if s.is_closed() {
            return Err("the vault was locked".into());
        }
        let ids = items::bring_back(&s.db(), &notes, &mut lost);
        crate::diaglog::note(&format!("transfer: {} files that came from the phone before the last save, {} put back in their place", notes.len(), ids.len()));
        Ok(ids)
    })();
    match found {
        Ok(ids) => {
            // Saved first, then the notes go (`Vault::forget_notes`).
            s.vault().notes_are_read();
            if !ids.is_empty() {
                s.mark_dirty();
                let _ = s.save();
                crate::closing::tell("transfer-arrived", serde_json::json!({ "items": ids.len() }));
                server::copies_for(s, ids);
            }
        }
        // (Read again after the next unlock.)
        Err(e) => crate::diaglog::note(&format!("transfer: the notes about files from the phone couldn't be used yet: {e}")),
    }
}

/// The vault is locking. Returns at once, also when a send to the phone is stuck.
pub fn stop() {
    server::on_lock();
}

/// A library backup was put back: the paired phones are read again.
pub fn library_replaced() {
    server::reload();
}

// ---- commands ---------------------------------------------------------------------

#[tauri::command]
pub(crate) fn transfer_status() -> server::Status {
    server::status()
}

#[tauri::command]
pub(crate) fn transfer_pair_start(state: tauri::State<'_, Shared>) -> Result<(), String> {
    sess(state.inner())?;
    server::pair_start()
}

#[tauri::command]
pub(crate) fn transfer_pair_confirm(yes: bool) -> Result<(), String> {
    server::pair_confirm(yes)
}

#[tauri::command]
pub(crate) fn transfer_pair_cancel() -> Result<(), String> {
    server::pair_cancel()
}

#[tauri::command]
pub(crate) async fn transfer_forget(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || server::forget(&id))
        .await
        .map_err(|e| e.to_string())?
}

/// Send items and folders: now, or when the phone connects (`waiting`).
#[tauri::command]
pub(crate) async fn transfer_send(media: Vec<i64>, folders: Vec<i64>) -> Result<server::Queued, String> {
    tauri::async_runtime::spawn_blocking(move || server::send(&media, &folders))
        .await
        .map_err(|e| e.to_string())?
}

/// Off the main thread: telling the phone can wait on a busy connection.
#[tauri::command]
pub(crate) async fn transfer_cancel() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(server::cancel).await.map_err(|e| e.to_string())?
}

/// Stop making playable copies of received files.
#[tauri::command]
pub(crate) fn transfer_copies_stop() -> Result<(), String> {
    server::cancel_copies()
}
