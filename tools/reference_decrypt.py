#!/usr/bin/env python3
"""
Independent Media Vault decrypter, written only from FORMAT.md.

It shares no code with the app. It exists for two reasons:
  1. The test suite runs it to prove FORMAT.md is complete and correct.
  2. It is a second, last-resort way to get files out of a vault.

Requirements:  pip install cryptography argon2-cffi mnemonic
Usage:         python reference_decrypt.py <vault folder> <output folder> [--recovery]
               (a vault without a password, or without encryption, opens without asking)
Damaged files are skipped and listed at the end. Nothing in the vault is changed.
"""
import atexit
import getpass
import io
import json
import os
import shutil
import sqlite3
import struct
import sys
import tempfile
import unicodedata

from argon2.low_level import Type, hash_secret_raw
from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.hashes import SHA256
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from mnemonic import Mnemonic

HEADER_LEN = 83
DB_OBJECT_ID = b"media-vault-db\x00\x00"


class Damaged(Exception):
    pass


# What a damaged or missing file can raise: noted, and the next one is tried.
PROBLEMS = (Damaged, InvalidTag, OSError, ValueError, KeyError, struct.error, sqlite3.Error)


def reason(e):
    return "damaged (its seal doesn't match)" if isinstance(e, InvalidTag) else str(e) or type(e).__name__


def master_from_password(h, password):
    s, k = h["password_slot"], h["kdf"]
    kek = hash_secret_raw(password.encode("utf-8"), bytes.fromhex(s["salt"]),
                          time_cost=k["iterations"], memory_cost=k["memory_kib"],
                          parallelism=k["parallelism"], hash_len=32, type=Type.ID, version=0x13)
    aad = ("media-vault/v1/slot/password/" + h["vault_id"]).encode()
    return AESGCM(kek).decrypt(bytes.fromhex(s["nonce"]), bytes.fromhex(s["wrapped_key"]), aad)


def master_from_open_slot(h):
    """A vault without a password: the master key is stored as-is (version 3)."""
    key = bytes.fromhex(h["open_slot"]["master_key"])
    assert len(key) == 32, "open_slot.master_key has the wrong length"
    return key


def master_from_recovery(h, words):
    words = " ".join(w.strip(".,0123456789").lower() for w in words.split() if w.strip(".,0123456789"))
    entropy = Mnemonic("english").to_entropy(words)
    s = h["recovery_slot"]
    kek = HKDF(algorithm=SHA256(), length=32, salt=bytes.fromhex(s["salt"]),
               info=b"media-vault/v1/recovery-kek").derive(bytes(entropy))
    aad = ("media-vault/v1/slot/recovery/" + h["vault_id"]).encode()
    return AESGCM(kek).decrypt(bytes.fromhex(s["nonce"]), bytes.fromhex(s["wrapped_key"]), aad)


def walk_packs(vault):
    """Map object id (bytes) -> (pack path, offset, length), by walking every pack."""
    found = {}
    packs = os.path.join(vault, "packs")
    if not os.path.isdir(packs):
        return found
    for name in sorted(os.listdir(packs)):
        if not name.endswith(".pack"):
            continue
        path = os.path.join(packs, name)
        size = os.path.getsize(path)
        with open(path, "rb") as f:
            if f.read(4) != b"MVPK":
                print(f"{name}: its first bytes are damaged; only files the library places in it are tried", file=sys.stderr)
                continue
            pos = 16
            while pos + 28 <= size:
                f.seek(pos)
                h = f.read(28)
                if h[:4] != b"MVPE":
                    break
                oid, n = h[4:20], struct.unpack("<Q", h[20:28])[0]
                if n == 0 or pos + 28 + n > size:
                    break  # interrupted write at the end
                found[oid] = (path, pos + 28, n)
                pos += 28 + n
    return found


def decrypt_object(master, path, object_id, out, offset=0, entry_len=None):
    """`master` None: a vault without encryption (only version 2 objects are read then)."""
    with open(path, "rb") as f:
        f.seek(offset)
        head = f.read(HEADER_LEN)
        if len(head) < HEADER_LEN or head[:4] != b"MVOB" or head[4] not in (1, 2):
            raise Damaged("not an object")
        c = head[6]
        length = struct.unpack("<Q", head[8:16])[0]
        if head[4] == 2:  # not encrypted: the plain bytes follow
            left = length
            while left:
                b = f.read(min(left, 1 << 20))
                if not b:
                    raise Damaged("it ends too early")
                out.write(b)
                left -= len(b)
        else:
            if master is None:
                raise Damaged("it is encrypted, in a vault without a key")
            prefix = head[16:23]
            data_key = AESGCM(master).decrypt(head[23:35], head[35:83], head[:23] + object_id)
            aead = AESGCM(data_key)
            size = 1 << c
            n = max(1, -(-length // size))
            aad = head[:8] + prefix + object_id
            for i in range(n):
                last = i == n - 1
                plain = length - i * size if last else size
                ct = f.read(plain + 16)
                nonce = prefix + struct.pack(">I", i) + bytes([1 if last else 0])
                out.write(aead.decrypt(nonce, ct, aad))
        if entry_len is None:
            if f.read(1) != b"":
                raise Damaged("unexpected extra data")
        elif f.tell() != offset + entry_len:
            raise Damaged("object length mismatch")


RESERVED = {"CON", "PRN", "AUX", "NUL", *(f"COM{i}" for i in range(1, 10)), *(f"LPT{i}" for i in range(1, 10))}


def safe_name(name):
    """A name Windows accepts (the same rule as vault-export)."""
    s = "".join("_" if c in '<>:"/\\|?*' or unicodedata.category(c) == "Cc" else c for c in name)
    s = s.rstrip(". ").lstrip() or "_"
    if s.split(".")[0].upper() in RESERVED:
        s = "_" + s
    return shorten(s)


def shorten(name, most=200):
    """At most 200 UTF-16 units (what Windows counts), keeping the ending: without ".jpg" a picture doesn't open."""
    def units(s):
        return len(s.encode("utf-16-le")) // 2
    if units(name) <= most:
        return name
    i = name.rfind(".")
    stem, ext = (name[:i], name[i:]) if i > 0 and units(name[i:]) <= 20 else (name, "")
    room, cut = most - units(ext), ""
    for c in stem:
        room -= units(c)
        if room < 0:
            break
        cut += c
    return cut.rstrip(" .") + ext


def free_path(d, name, taken):
    """A free path for `name` in `d`: "photo.jpg", else "photo (2).jpg", "photo (3).jpg", ...
    (the same rule as vault-export; names differing only in case count as taken)."""
    i = name.rfind(".")
    stem, ext = (name[:i], name[i:]) if i > 0 else (name, "")
    n = 1
    while True:
        p = os.path.join(d, name if n == 1 else f"{stem} ({n}){ext}")
        if p.lower() not in taken and not os.path.exists(p):
            taken.add(p.lower())
            return p
        n += 1


def read_header(vault):
    """vault.json, or its copy when it is lost or damaged."""
    why = None
    for name in ("vault.json", "vault.json.bak"):
        try:
            with open(os.path.join(vault, name), encoding="utf-8") as f:
                h = json.load(f)
            if h["format"] != "media-vault":
                raise ValueError("not a media vault")
            break
        except (OSError, ValueError, KeyError) as e:
            why = why or f"{name}: {e}"
    else:
        sys.exit(f"No readable vault.json ({why}). The app may have kept a copy in its settings folder (vault-headers).")
    if h["version"] not in (1, 2, 3, 4):
        sys.exit(f"Vault format {h['version']} is newer than this program.")
    return h


def open_library(data):
    """The library from memory, so it is never written anywhere decrypted."""
    db = sqlite3.connect(":memory:")
    if hasattr(db, "deserialize"):  # Python 3.11 and later
        db.deserialize(data)
    else:
        db.close()
        # Older Python can only open a file. It is deleted at the end.
        tmp = tempfile.TemporaryDirectory()
        atexit.register(tmp.cleanup)
        path = os.path.join(tmp.name, "library.db")
        with open(path, "wb") as f:
            f.write(data)
        db = sqlite3.connect(path)
        atexit.register(db.close)
    if db.execute("PRAGMA quick_check").fetchone()[0] != "ok":
        raise Damaged("the library is damaged inside")
    db.execute("SELECT COUNT(*) FROM media").fetchone()
    return db


def load_library(vault, master):
    """The library, or the newest earlier copy of it that is fine."""
    copies = [os.path.join(vault, "meta.db.enc")]
    backups = os.path.join(vault, "meta-backups")
    if os.path.isdir(backups):
        names = [n for n in os.listdir(backups) if n.startswith("meta-") and n.endswith(".db.enc")]
        copies += [os.path.join(backups, n) for n in sorted(names, reverse=True)]
    for path in copies:
        try:
            out = io.BytesIO()
            decrypt_object(master, path, DB_OBJECT_ID, out)
            db = open_library(out.getvalue())
            if path != copies[0]:
                print(f"Note: the library is damaged; using an earlier copy ({os.path.basename(path)})", file=sys.stderr)
            return db
        except PROBLEMS as e:
            print(f"{os.path.basename(path)} can't be used: {reason(e)}", file=sys.stderr)
    sys.exit("No copy of the library can be read.")


def rows(db, sql):
    """Rows of a table that older vaults may not have."""
    try:
        return db.execute(sql).fetchall()
    except sqlite3.Error:
        return []


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    unknown = [a for a in sys.argv[1:] if a.startswith("--") and a != "--recovery"]
    if len(args) != 2 or unknown:
        sys.exit(__doc__.strip())
    vault, dest = args
    h = read_header(vault)
    if h.get("plain") and not h.get("converting"):
        master = None
    elif "--recovery" in sys.argv:
        master = master_from_recovery(h, sys.stdin.read() if not sys.stdin.isatty() else input("Recovery words: "))
    elif h.get("open_slot"):
        master = master_from_open_slot(h)
    else:
        master = master_from_password(h, sys.stdin.readline().rstrip("\n") if not sys.stdin.isatty() else getpass.getpass())

    db = load_library(vault, master)
    packed = walk_packs(vault)
    # Where the library says each object is: used when walking a pack stopped at a damaged place.
    listed = {bytes.fromhex(o): (os.path.join(vault, "packs", f"media-{p:06}.pack"), off, n)
              for o, p, off, n in rows(db, "SELECT object_id, pack, offset, length FROM objects WHERE kind = 1")}
    ordinary = {o: [x for x in (p, prev) if x] for o, p, prev in rows(db, "SELECT object_id, path, prev FROM plain_files")}
    folders = {i: (p, n) for i, p, n in db.execute("SELECT id, parent_id, name FROM folders")}

    # What is in the trash is written too, in a folder of its own (the same rule as vault-export).
    top = {safe_name(n).lower() for p, n in folders.values() if p is None}
    trash, k = "Trash", 1
    while trash.lower() in top:
        k += 1
        trash = f"Trash ({k})"

    def folder_path(fid, deleted):
        parts = []
        while fid is not None:
            parent, name = folders[fid]
            parts.append(safe_name(name))
            fid = parent
        return os.path.join(dest, *([trash] if deleted else []), *reversed(parts))

    def write_item(obj, out):
        for p in [*ordinary.get(obj, []), f".new/{obj}"]:  # a vault without encryption
            path = os.path.join(vault, "Files", *p.split("/"))
            if os.path.isfile(path):
                with open(path, "rb") as f:
                    shutil.copyfileobj(f, out, 1 << 20)
                return
        oid = bytes.fromhex(obj)
        place = packed.get(oid) or listed.get(oid)
        if place:
            path, off, n = place
            decrypt_object(master, path, oid, out, off, n)
        else:  # vaults from the first app version: one file per object
            decrypt_object(master, os.path.join(vault, "media", obj[:2], obj + ".bin"), oid, out)

    count, failed, taken = 0, [], set()
    # Same order as vault-export, so two items with one name get the same "(2)".
    has_trash = any(c[1] == "deleted_at" for c in db.execute("PRAGMA table_info(media)"))  # (vaults from the first versions: no)
    for obj, name, fid, deleted in db.execute(
            f"SELECT object_id, original_name, folder_id, {'deleted_at IS NOT NULL' if has_trash else '0'} "
            "FROM media ORDER BY folder_id, original_name").fetchall():
        path = None
        try:
            d = folder_path(fid, deleted)
            os.makedirs(d, exist_ok=True)
            path = free_path(d, safe_name(name), taken)
            with open(path, "xb") as out:
                write_item(obj, out)
            count += 1
        except PROBLEMS as e:
            # One damaged file doesn't stop the rest; half of it isn't left behind.
            failed.append((name, reason(e)))
            if path and os.path.exists(path):
                os.remove(path)
    print(f"exported {count} files")
    if failed:
        print(f"{len(failed)} could not be exported:")
        for name, why in failed:
            print(f"  {name}: {why}")
        sys.exit(1)


if __name__ == "__main__":
    main()
