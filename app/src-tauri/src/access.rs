//! Login history: when the vault was last opened (and on which PC), and how
//! many wrong passwords were tried since.
//!
//! Failed attempts can't go into the encrypted library (the key isn't known
//! yet), so they are counted in a small plain file in the vault folder,
//! `attempts.json`, holding only times. Successful unlocks are kept inside
//! the encrypted library.

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use vault_core::Vault;

use crate::session::Session;

const ATTEMPTS_FILE: &str = "attempts.json";
const KEEP: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    /// Seconds since 1970.
    pub at: i64,
    pub computer: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoginInfo {
    /// The previous time the vault was opened (none the first time).
    pub last: Option<Opened>,
    /// Wrong passwords or recovery words tried since then.
    pub failed: Vec<i64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Attempts {
    failed: Vec<i64>,
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this PC".into())
}

fn read_attempts(vault: &Path) -> Attempts {
    std::fs::read(vault.join(ATTEMPTS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_attempts(vault: &Path, a: &Attempts) {
    let tmp = vault.join(format!("{ATTEMPTS_FILE}.tmp"));
    if let Ok(json) = serde_json::to_vec(a)
        && std::fs::write(&tmp, json).is_ok()
    {
        let _ = std::fs::rename(&tmp, vault.join(ATTEMPTS_FILE));
    }
}

/// Note a wrong password or wrong recovery words (best effort).
pub fn record_failure(vault: &Path) {
    if !vault_core::is_vault(vault) {
        return;
    }
    let mut a = read_attempts(vault);
    a.failed.push(crate::library::now_secs());
    let n = a.failed.len();
    if n > KEEP {
        a.failed.drain(..n - KEEP);
    }
    write_attempts(vault, &a);
}

/// How long the other vaults' headers are waited for (a network drive that is
/// away can take half a minute to say so).
const HEADERS_WITHIN: Duration = Duration::from_secs(1);

/// The password didn't fit the vault it was typed for: which of these does it
/// open? Only their headers are read, and nothing in them changes. Each one
/// takes as long as an unlock, so guessing gets no quicker. Drives that aren't
/// there are left out.
pub fn fits_another(vaults: &[String], password: &str) -> Option<String> {
    let (tx, rx) = mpsc::channel();
    for (i, path) in vaults.iter().enumerate() {
        let (tx, path) = (tx.clone(), path.clone());
        std::thread::spawn(move || {
            let _ = tx.send((i, vault_core::read_header(Path::new(&path)).ok()));
        });
    }
    drop(tx);
    let until = Instant::now() + HEADERS_WITHIN;
    let mut found = Vec::new();
    while let Ok(x) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        found.push(x);
    }
    found.sort_by_key(|(i, _)| *i);
    found
        .into_iter()
        .filter_map(|(i, h)| Some((i, h?)))
        // (A second copy isn't opened by itself.)
        .find(|(_, h)| h.second_copy.is_none() && Vault::password_fits(h, password).unwrap_or(false))
        .map(|(i, _)| vaults[i].clone())
}

/// After a successful unlock: what to tell the user, then start a fresh count.
pub fn on_unlock(s: &Session) -> LoginInfo {
    let root = s.vault().root().to_path_buf();
    let history: Vec<Opened> = s
        .db()
        .query_row("SELECT value FROM settings WHERE key = 'unlock_history'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    let last = history.last().cloned();
    let since = last.as_ref().map(|l| l.at).unwrap_or(0);
    let failed: Vec<i64> = read_attempts(&root).failed.into_iter().filter(|t| *t >= since).collect();
    write_attempts(&root, &Attempts::default());

    let mut history = history;
    history.push(Opened { at: crate::library::now_secs(), computer: computer_name() });
    let n = history.len();
    if n > 20 {
        history.drain(..n - 20);
    }
    if let Ok(json) = serde_json::to_string(&history) {
        let _ = s.db().execute(
            "INSERT INTO settings(key, value) VALUES ('unlock_history', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [json],
        );
        s.mark_dirty();
    }
    LoginInfo { last, failed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;

    #[test]
    fn a_password_is_tried_on_the_other_vaults_without_touching_them() {
        let t = tempfile::tempdir().unwrap();
        let make = |name: &str, pw: &str| {
            let (s, _) = session::create(t.path().to_str().unwrap(), name, pw, vault_core::KdfParams::TEST_ONLY).unwrap();
            s.vault().root().display().to_string()
        };
        let (a, b) = (make("A", "password of a"), make("B", "password of b"));
        let look = |p: &str| {
            let mut l: Vec<_> = std::fs::read_dir(p).unwrap().flatten().map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap())).collect();
            l.sort();
            l
        };
        let before = (look(&a), look(&b));
        let gone = t.path().join("drive that is away").display().to_string();
        let all = [gone, a.clone(), b.clone()];
        assert_eq!(fits_another(&all, "password of b"), Some(b.clone()));
        assert_eq!(fits_another(&all, "nobody's password"), None);
        assert_eq!(fits_another(&[], "password of b"), None);
        assert_eq!((look(&a), look(&b)), before);
        // Only a wrong password counts as one.
        let e = session::unlock(&a, "password of b").err().unwrap();
        assert!(session::was_wrong_key(&e));
        let open = session::unlock(&a, "password of a").unwrap();
        let e = session::unlock(&a, "password of a").err().unwrap();
        assert!(!session::was_wrong_key(&e), "{e}");
        drop(open);
        assert!(!session::was_wrong_key(&session::unlock(&all[0], "x").err().unwrap()));
        assert!(session::was_wrong_key(&session::unlock_with_recovery(&a, "not the words").err().unwrap()));
    }

    #[test]
    fn counts_wrong_passwords_between_unlocks() {
        let t = tempfile::tempdir().unwrap();
        let (s, _) = session::create(t.path().to_str().unwrap(), "V", "long enough pw", vault_core::KdfParams::TEST_ONLY).unwrap();
        let root = s.vault().root().to_path_buf();
        let first = on_unlock(&s);
        assert!(first.last.is_none());
        assert!(first.failed.is_empty());
        s.save().unwrap();
        drop(s);

        record_failure(&root);
        record_failure(&root);
        record_failure(&t.path().join("not a vault")); // ignored
        let s = session::unlock(root.to_str().unwrap(), "long enough pw").unwrap();
        let info = on_unlock(&s);
        assert!(info.last.is_some());
        assert_eq!(info.failed.len(), 2);
        // The count starts again.
        assert!(on_unlock(&s).failed.is_empty());
    }
}
