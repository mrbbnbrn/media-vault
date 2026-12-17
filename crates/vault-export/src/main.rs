//! vault-export — standalone rescue tool for Media Vault.
//!
//! Works without the main app, its web engine, or anything installed.
//! Never modifies the vault.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use vault_core::open::{is_sound, open_library};
use vault_core::vault::Refused;
use vault_core::{Access, Error, ObjectKind, Vault, db, export, read_header};

const USAGE: &str = "\
vault-export — get your files out of a Media Vault, without the main app.

USAGE
  vault-export info    <vault folder>
  vault-export verify  <vault folder> [--recovery]
  vault-export export  <vault folder> <output folder> [--recovery]
  vault-export dump-db <vault folder> <output file.db> [--recovery]

COMMANDS
  info     Show basic facts about the vault (no password needed).
  verify   Check every encrypted file for damage. Changes nothing.
  export   Decrypt every file into <output folder>, with original names
           and folders. Damaged files are skipped and listed at the end.
  dump-db  Save the decrypted library database as a normal SQLite file.

OPTIONS
  --recovery   Unlock with the 24-word recovery key instead of the password.

You will be asked for the password or recovery words; they are never
accepted on the command line. A vault without a password opens without
asking (unless --recovery is given).
";

/// What was typed: the words without options, and the options.
#[derive(Debug, Default, PartialEq)]
struct Asked<'a> {
    words: Vec<&'a str>,
    recovery: bool,
    help: bool,
}

/// An option this program doesn't know is an error (a mistyped `--recovery`
/// would otherwise ask for a password).
fn parse(args: &[String]) -> Result<Asked<'_>, String> {
    let mut out = Asked::default();
    for a in args {
        match a.as_str() {
            "--recovery" => out.recovery = true,
            "--help" | "-h" => out.help = true,
            o if o.starts_with("--") => return Err(format!("unknown option {o}")),
            w => out.words.push(w),
        }
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Asked { words: pos, recovery, help } = match parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: {e}\n");
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if help || pos.is_empty() {
        print!("{USAGE}");
        return if help { ExitCode::SUCCESS } else { ExitCode::from(2) };
    }
    let result = match (pos[0], pos.len()) {
        ("info", 2) => info(pos[1].into()),
        ("verify", 2) => verify(pos[1].into(), recovery),
        ("export", 3) => run_export(pos[1].into(), pos[2].into(), recovery),
        ("dump-db", 3) => dump_db(pos[1].into(), pos[2].into(), recovery),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            eprintln!("\nError: {e}");
            ExitCode::FAILURE
        }
    }
}

type R = Result<ExitCode, Box<dyn std::error::Error>>;

fn unlock(root: &Path, recovery: bool) -> Result<Vault, Box<dyn std::error::Error>> {
    if recovery {
        eprintln!("Type or paste the 24 recovery words, then press Enter (twice if needed):");
        let mut words = String::new();
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let line = line?;
            words.push_str(&line);
            words.push(' ');
            if words
                .split_whitespace()
                .filter(|w| w.chars().any(|c| c.is_ascii_alphabetic()))
                .count()
                >= 24
                || line.trim().is_empty()
            {
                break;
            }
        }
        eprintln!("Unlocking...");
        Ok(Vault::unlock_with_recovery(root, &words, Access::ReadOnly)?)
    } else if read_header(root)?.is_passwordless() {
        eprintln!("This vault has no password; opening it...");
        Ok(Vault::open_without_password(root, Access::ReadOnly)?)
    } else {
        let pw = rpassword::prompt_password("Password: ")?;
        eprintln!("Unlocking (this takes a second)...");
        Ok(Vault::unlock(root, &pw, Access::ReadOnly)?)
    }
}

fn load_conn(v: &Vault) -> Result<db::Connection, Box<dyn std::error::Error>> {
    // The newest copy that decrypts and is sound inside. It also says where
    // each file lives in the packs; if anything is missing from that index,
    // the packs are scanned automatically.
    let lib = open_library(v)?;
    if let Some(b) = lib.backup {
        eprintln!(
            "Note: the main database was damaged; using backup {}",
            b.display()
        );
    }
    Ok(lib.conn)
}

fn info(root: PathBuf) -> R {
    let h = read_header(&root)?;
    println!("Vault:          {}", root.display());
    println!("Format:         {} v{}", h.format, h.version);
    println!("Vault id:       {}", h.vault_id);
    println!("Created (unix): {}", h.created_at);
    if h.plain {
        println!("Encryption:     none (media are ordinary files in Files/)");
    } else if h.is_passwordless() {
        println!("Password:       none (anyone with this folder can open it)");
    }
    if h.second_copy.is_some() {
        println!("Second copy:    yes (the app keeps it up to date from the vault itself)");
    }
    println!(
        "Password KDF:   {:?}, {} MiB, {} passes, {} lanes",
        h.kdf.alg,
        h.kdf.memory_kib / 1024,
        h.kdf.iterations,
        h.kdf.parallelism
    );
    Ok(ExitCode::SUCCESS)
}

fn verify(root: PathBuf, recovery: bool) -> R {
    let v = unlock(&root, recovery)?;
    let conn = load_conn(&v)?;
    println!("Database: OK");

    let items = export::list_items(&conn, None)?;
    let mut bad = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let r = vault_core::ObjectId::from_hex(&item.object_id)
            .and_then(|id| v.verify_object(ObjectKind::Media, &id));
        if let Err(e) = r {
            bad.push(format!("{}: {e}", item.original_name));
        }
        progress(i + 1, items.len(), "Checking");
    }
    eprintln!();
    let on_disk = v.list_objects(ObjectKind::Media)?.len();
    println!("Files in library: {}", items.len());
    println!("Encrypted files on disk: {on_disk}");
    if bad.is_empty() {
        println!("All files are intact.");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("{} damaged or missing file(s):", bad.len());
        for b in &bad {
            println!("  {b}");
        }
        Ok(ExitCode::FAILURE)
    }
}

fn run_export(root: PathBuf, out: PathBuf, recovery: bool) -> R {
    if out.exists() && std::fs::read_dir(&out)?.next().is_some() {
        eprintln!(
            "Note: {} is not empty; existing files are never overwritten.",
            out.display()
        );
    }
    let v = unlock(&root, recovery)?;
    let conn = load_conn(&v)?;
    let items = export::list_items(&conn, None)?;
    let total: u64 = items.iter().map(|i| i.size).sum();
    eprintln!(
        "Exporting {} files ({:.1} GB) to {}",
        items.len(),
        total as f64 / 1e9,
        out.display()
    );
    let report = export::export_items(&v, &conn, &items, &out, |d, t, _| {
        progress(d, t, "Exporting")
    })?;
    eprintln!();
    println!(
        "Exported {} files ({:.1} GB).",
        report.exported,
        report.bytes as f64 / 1e9
    );
    if report.failed.is_empty() {
        Ok(ExitCode::SUCCESS)
    } else {
        println!("{} file(s) could not be exported:", report.failed.len());
        for (name, why) in &report.failed {
            println!("  {name}: {why}");
        }
        Ok(ExitCode::FAILURE)
    }
}

fn dump_db(root: PathBuf, out: PathBuf, recovery: bool) -> R {
    if out.exists() {
        return Err(format!("{} already exists", out.display()).into());
    }
    let v = unlock(&root, recovery)?;
    // A sound copy if there is one, else whatever still decrypts.
    let sound = v.load_db_with(|b| {
        if is_sound(&b) { Ok(b) } else { Err(Refused::Damaged(Error::Corrupt("the library is damaged inside".into()))) }
    });
    let bytes = match sound {
        Ok(l) => l.value,
        Err(e) => {
            eprintln!("Note: no copy of the library is fully sound ({e}); writing the newest one that decrypts.");
            v.load_db()?.0
        }
    };
    std::fs::write(&out, &bytes[..])?;
    println!("Wrote {} — this file is NOT encrypted.", out.display());
    Ok(ExitCode::SUCCESS)
}

fn progress(done: usize, total: usize, what: &str) {
    if done == total || done.is_multiple_of(25) {
        eprint!("\r{what} {done}/{total}");
        let _ = io::stderr().flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistyped_option_is_an_error_not_a_password_question() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = args(&["export", "V", "out", "--recovery"]);
        assert_eq!(parse(&a).unwrap(), Asked { words: vec!["export", "V", "out"], recovery: true, help: false });
        assert!(parse(&args(&["export", "V", "out", "--recover"])).unwrap_err().contains("--recover"));
    }
}
