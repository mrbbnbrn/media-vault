//! A copy of each vault's `vault.json` on this PC, next to the settings
//! (`vault-headers/<vault id>.json`).
//!
//! vault.json and vault.json.bak hold the only wrapped copies of the vault's
//! key, side by side in the same folder: if both are lost (a bad spot on the
//! drive, a sync app, a hand), neither the password nor the 24 words open
//! anything any more. With this copy they still do: the start screen says
//! the key file is missing, and unlocking as usual puts it back.
//!
//! The copy is as safe as vault.json itself: it opens nothing without the
//! password or the words. It is replaced whenever either changes (an old
//! one would keep an old password working), and a vault that opens without
//! a password gets none, because there vault.json holds the key itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use vault_core::Vault;
use vault_core::vault::{HeaderKey, VaultHeader, misses_header};

use crate::diaglog;
use crate::session::Session;

const DIR: &str = "vault-headers";
/// Which vault was where (vault id → folder), to find the right copy first.
const PLACES: &str = "places.json";

static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(config_dir: &Path) {
    let _ = CONFIG_DIR.set(config_dir.to_path_buf());
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn places(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read(dir.join(PLACES)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// After unlocking, and after every change of the password, the recovery
/// words or the encryption: the copy is what vault.json is now.
pub fn keep(config_dir: &Path, s: &Session) {
    if crate::selftest::enabled() {
        return;
    }
    let root = s.vault().root().to_path_buf();
    keep_header(config_dir, &root, &s.header());
}

fn keep_header(config_dir: &Path, root: &Path, h: &VaultHeader) {
    let dir = config_dir.join(DIR);
    // Only a plain file name, whatever vault.json says.
    if h.vault_id.is_empty() || !h.vault_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let file = dir.join(format!("{}.json", h.vault_id));
    let mut known = places(&dir);
    if !h.has_password() || h.open_slot.is_some() || h.is_plain() {
        let _ = std::fs::remove_file(&file);
        if known.remove(&h.vault_id).is_some()
            && let Ok(json) = serde_json::to_vec_pretty(&known)
        {
            let _ = write(&dir.join(PLACES), &json);
        }
        return;
    }
    let kept = std::fs::create_dir_all(&dir)
        .and_then(|()| write(&file, &serde_json::to_vec_pretty(h).map_err(std::io::Error::other)?));
    if let Err(e) = kept {
        // Never an old one that still opens with the password from before.
        let _ = std::fs::remove_file(&file);
        diaglog::note(&format!("the copy of vault.json on this PC couldn't be written ({:?})", e.kind()));
        return;
    }
    let here = root.display().to_string();
    if known.get(&h.vault_id) != Some(&here) {
        known.insert(h.vault_id.clone(), here);
        if let Ok(json) = serde_json::to_vec_pretty(&known) {
            let _ = write(&dir.join(PLACES), &json);
        }
    }
}

/// The copies on this PC, the one last seen in `root` first.
fn copies(config_dir: &Path, root: &Path) -> Vec<VaultHeader> {
    let dir = config_dir.join(DIR);
    let known = places(&dir);
    let here = root.display().to_string();
    let mut out: Vec<(bool, VaultHeader)> = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "json") || p.file_name().is_some_and(|n| n == PLACES) {
            continue;
        }
        if let Some(h) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<VaultHeader>(&b).ok()) {
            out.push((known.get(&h.vault_id) != Some(&here), h));
        }
    }
    out.sort_by_key(|(elsewhere, _)| *elsewhere);
    out.into_iter().map(|(_, h)| h).collect()
}

/// A vault folder whose vault.json is lost: whether this PC has a copy that
/// may fit. None: its vault.json is there (or it isn't a vault at all).
pub fn lost(root: &Path) -> Option<bool> {
    misses_header(root).then(|| CONFIG_DIR.get().is_some_and(|d| !copies(d, root).is_empty()))
}

/// Put vault.json back when it is lost, with the copy this password (or
/// these words) opens and whose key really opens the vault's library.
/// True: it is back, unlock as usual.
pub fn put_back(root: &Path, key: &HeaderKey) -> bool {
    let Some(dir) = CONFIG_DIR.get() else { return false };
    put_back_from(dir, root, key)
}

fn put_back_from(config_dir: &Path, root: &Path, key: &HeaderKey) -> bool {
    if !misses_header(root) {
        return false;
    }
    for h in copies(config_dir, root) {
        match Vault::restore_header(root, &h, key) {
            Ok(true) => {
                diaglog::note("unlock: vault.json was lost; put back from the copy on this PC");
                return true;
            }
            Ok(false) => {}
            Err(e) => {
                diaglog::note(&format!("unlock: vault.json is lost and couldn't be put back: {}", crate::session::log_error(&e)));
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session;
    use vault_core::KdfParams;

    #[test]
    fn a_lost_vault_json_is_put_back_and_an_old_password_never_comes_back() {
        let t = tempfile::tempdir().unwrap();
        let cfg = t.path().join("settings");
        let parent = t.path().join("vaults");
        std::fs::create_dir(&parent).unwrap();
        let make = |name: &str| session::create(parent.to_str().unwrap(), name, "the first password", KdfParams::TEST_ONLY).unwrap();
        let (s, words) = make("V");
        let (other, _) = make("W");
        let root = s.vault().root().to_path_buf();
        // (Something in the packs, like in any real vault.)
        s.vault().add_object(vault_core::ObjectKind::Media, &b"x"[..]).unwrap();
        s.mark_dirty();
        s.save().unwrap();
        keep(&cfg, &other);
        keep(&cfg, &s);
        s.vault_mut().change_password("the second password").unwrap();
        keep(&cfg, &s);
        drop((s, other));

        let lose = || {
            let _ = std::fs::remove_file(root.join("vault.json"));
            let _ = std::fs::remove_file(root.join("vault.json.bak"));
        };
        lose();
        assert!(!put_back_from(&cfg, &root, &HeaderKey::Password("the first password")), "the old password opens nothing");
        assert!(misses_header(&root));
        assert!(put_back_from(&cfg, &root, &HeaderKey::Password("the second password")));
        let s = session::unlock(root.to_str().unwrap(), "the second password").unwrap();
        drop(s);
        lose();
        assert!(put_back_from(&cfg, &root, &HeaderKey::Words(&words.join(" "))));
        let s = session::unlock(root.to_str().unwrap(), "the second password").unwrap();

        // Without a password vault.json holds the key itself: no copy anywhere.
        let file = cfg.join(DIR).join(format!("{}.json", s.header().vault_id));
        assert!(file.is_file());
        s.vault_mut().turn_password_off().unwrap();
        keep(&cfg, &s);
        assert!(!file.exists());
        assert!(!places(&cfg.join(DIR)).contains_key(&s.header().vault_id));
    }
}
