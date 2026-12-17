//! Too little memory is not damage. One test in a file of its own: SQLite's
//! limit holds for the whole process.

use rusqlite::ffi;
use vault_core::db::{self, Connection};
use vault_core::open::open_library;
use vault_core::{Access, KdfParams, Vault};

const PW: &str = "low memory password";

/// At most `more` bytes on top of what SQLite has now (None: no limit).
fn limit(more: Option<i64>) {
    // SAFETY: plain calls that take and give numbers.
    unsafe {
        ffi::sqlite3_hard_heap_limit64(match more {
            Some(m) => ffi::sqlite3_memory_used() + m,
            None => 0,
        });
    }
}

fn tags(c: &Connection) -> i64 {
    c.query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0)).unwrap()
}

#[test]
fn too_little_memory_is_not_damage() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("v");
    let (v, _) = Vault::create(&root, PW, KdfParams::TEST_ONLY).unwrap();
    let conn = db::create_empty().unwrap();
    v.save_db(&db::serialize(&conn).unwrap()).unwrap();
    for i in 0..4000 {
        conn.execute("INSERT INTO tags(name) VALUES (?1 || hex(zeroblob(1000)))", [i]).unwrap();
    }
    let big = db::serialize(&conn).unwrap();
    v.save_db(&big).unwrap();
    drop((v, conn));

    // The small backup would fit, the library doesn't: an error, not the older one.
    let v = Vault::unlock(&root, PW, Access::ReadWrite).unwrap();
    limit(Some(big.len() as i64 / 2));
    let r = open_library(&v).map(|l| l.backup);
    limit(None);
    assert!(r.as_ref().is_err_and(|e| e.is_out_of_memory()), "{r:?}");
    let lib = open_library(&v).unwrap();
    assert!(lib.backup.is_none() && !v.fell_back());
    assert_eq!(tags(&lib.conn), 4000);

    // Making it smaller, stopped by the limit at any point: the library is still there.
    for eighths in 0..30 {
        let c = db::load(&big).unwrap();
        c.execute("DELETE FROM tags WHERE id % 2 = 0", []).unwrap();
        limit(Some(big.len() as i64 * eighths / 8));
        let c = db::compacted(c);
        limit(None);
        assert_eq!(tags(&c), 2000, "{eighths}");
    }
}
