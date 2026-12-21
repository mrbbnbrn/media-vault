//! The panic key: a combination that locks the vault from anywhere, also
//! while another program is in front. Windows gives a combination to one
//! program only. When another one has it, that is remembered (the window says
//! so) and tried again every now and then; in the app's own window it works
//! all the same (panickey.ts).
//!
//! Everything here that touches the registration runs on the main thread.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::activity::LockReason;
use crate::{Shared, diaglog, lock_now};

pub const USUAL: &str = "Ctrl+Shift+L";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PanicKey {
    key: String,
    /// It works while other programs are in front. False: another program has it.
    everywhere: bool,
}

static NOW: Mutex<Option<PanicKey>> = Mutex::new(None);

/// Whether a combination can be the panic key: "Ctrl+Shift+L", "Alt+Shift+9",
/// "Ctrl+F8". Two of Ctrl, Alt and Shift (one is enough for F1 to F11), always
/// in this order, so no ordinary shortcut of any program is taken away. Not
/// Ctrl+Alt with a letter or number: that is how many keyboards write @ or €.
/// (The window has the same rules: panickey.ts.)
pub fn valid(key: &str) -> bool {
    let mut parts: Vec<&str> = key.split('+').collect();
    let last = parts.pop().unwrap_or_default();
    let mods = parts.join("+");
    let f: Option<u32> = last.strip_prefix('F').filter(|n| !n.starts_with('0')).and_then(|n| n.parse().ok());
    let letter = matches!(last.as_bytes(), [b'A'..=b'Z' | b'0'..=b'9']);
    match (mods.as_str(), f) {
        ("Ctrl" | "Alt", Some(n)) => (1..=11).contains(&n) && n != 4, // Ctrl+F4 and Alt+F4 close things
        ("Ctrl+Alt", Some(n)) => (1..=11).contains(&n),
        ("Ctrl+Shift" | "Alt+Shift" | "Ctrl+Alt+Shift", Some(n)) => (1..=11).contains(&n),
        ("Ctrl+Shift", None) => letter && !matches!(last, "T" | "Z"), // the app's own
        ("Alt+Shift", None) => letter,
        ("Ctrl+Alt+Shift", None) => letter && last != "T",
        _ => false,
    }
}

/// Ask Windows for this key, in place of the one before. On the main thread.
pub fn ask_for(app: &AppHandle, key: &str) {
    let before = NOW.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if before.as_ref().is_some_and(|b| b.key == key && b.everywhere) {
        return;
    }
    let keys = app.global_shortcut();
    let _ = keys.unregister_all();
    let got = key.parse::<Shortcut>().map_err(|e| e.to_string()).and_then(|k| keys.register(k).map_err(|e| e.to_string()));
    let now = PanicKey { key: key.into(), everywhere: got.is_ok() };
    if before.as_ref() == Some(&now) {
        return;
    }
    diaglog::note(&match got {
        Ok(()) => format!("panic key: {key}"),
        Err(e) => format!("panic key: {key} only works in this window, another program has it ({e})"),
    });
    *NOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(now.clone());
    let _ = app.emit("panic-key", now);
}

/// The settings may have changed. From any thread, waits for nothing.
pub fn set(app: &AppHandle, key: &str) {
    let (a, key) = (app.clone(), key.to_string());
    let _ = app.run_on_main_thread(move || ask_for(&a, &key));
}

/// Called every two seconds: a key another program had is asked for again twice a minute.
pub fn look_again(app: &AppHandle) {
    static TURN: AtomicU32 = AtomicU32::new(0);
    if TURN.fetch_add(1, Ordering::Relaxed) % 15 != 14 {
        return;
    }
    let missing = NOW.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|n| !n.everywhere);
    if let Some(n) = missing {
        set(app, &n.key);
    }
}

#[tauri::command]
pub fn panic_key() -> Option<PanicKey> {
    NOW.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Pressed in the app's own window (Windows gave the key to another program).
#[tauri::command]
pub fn panic_key_pressed(app: AppHandle, state: State<'_, Shared>) {
    lock_now(&app, state.inner(), LockReason::PanicKey);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_combinations_nothing_else_needs() {
        for k in [USUAL, "Ctrl+Alt+Shift+9", "Alt+Shift+A", "Ctrl+F8", "Alt+F11", "Ctrl+Alt+F1", "Ctrl+Shift+F4"] {
            assert!(valid(k), "{k}");
            assert!(k.parse::<Shortcut>().is_ok(), "{k} is a key for Windows too");
        }
        for k in ["", "L", "Ctrl+L", "Shift+L", "Ctrl+Alt+Q", "Shift+Ctrl+L", "Ctrl+Shift+T", "Ctrl+Shift+Z", "Alt+F4", "Ctrl+F4", "F8", "Shift+F8", "Ctrl+F12", "Ctrl+F0", "Ctrl+F08", "Ctrl+Shift+l", "Ctrl+Shift+Ç", "Ctrl+Shift+", "Ctrl+Shift+Tab"] {
            assert!(!valid(k), "{k}");
        }
    }
}
