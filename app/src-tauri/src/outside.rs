//! What was written outside the vault (an export, a shared archive) shown in
//! Explorer: "Open folder" on the result. The window names no path: only what
//! this app wrote last can be shown.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static EXPORT: Mutex<Option<PathBuf>> = Mutex::new(None);
static SHARE: Mutex<Option<PathBuf>> = Mutex::new(None);

fn slot(what: &str) -> Result<&'static Mutex<Option<PathBuf>>, String> {
    match what {
        "export" => Ok(&EXPORT),
        "share" => Ok(&SHARE),
        _ => Err(format!("Unknown result: {what}")),
    }
}

/// An export ended in this folder, or this archive was made (empty: nothing was written).
pub fn note(what: &str, path: &str) {
    if let Ok(s) = slot(what) {
        *s.lock().unwrap_or_else(|e| e.into_inner()) = (!path.is_empty()).then(|| PathBuf::from(path));
    }
}

/// Where the last one is, if it is still there.
fn made(what: &str) -> Result<PathBuf, String> {
    let path = slot(what)?.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or("There is nothing to open.")?;
    if !path.exists() {
        return Err(format!("{} isn't there any more.", path.display()));
    }
    Ok(path)
}

/// Open the folder the last export went to, or the folder of the last archive with the archive marked.
#[tauri::command]
pub fn show_made(what: String) -> Result<(), String> {
    show(&made(&what)?)
}

#[cfg(windows)]
fn show(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("explorer");
    if path.is_dir() {
        c.arg(path);
    } else {
        // (Explorer reads its own command line: the quotes belong around the path only.)
        c.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    c.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(not(windows))]
fn show(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_written_last_and_is_still_there_is_shown() {
        let t = tempfile::tempdir().unwrap();
        assert!(made("export").is_err(), "nothing yet");
        let dir = t.path().join("Beach 2");
        std::fs::create_dir(&dir).unwrap();
        note("export", &dir.display().to_string());
        assert_eq!(made("export").unwrap(), dir);
        assert!(made("share").is_err(), "an archive is something else");
        std::fs::remove_dir(&dir).unwrap();
        assert!(made("export").unwrap_err().contains("any more"));
        note("export", "");
        assert!(made("export").is_err());
        note("C:\\Windows", "x");
        assert!(made("C:\\Windows").is_err(), "the window can't name a path");
    }
}
