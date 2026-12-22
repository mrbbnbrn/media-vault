//! Media Vault core: everything that touches encryption and the on-disk format.
//!
//! The UI never handles keys or encrypted bytes directly; it goes through
//! [`Vault`]. The format is documented in FORMAT.md, which is also copied
//! into every vault folder.

pub mod crypto;
pub mod db;
mod drive;
pub mod error;
pub mod export;
pub mod half;
pub mod keylock;
pub mod known;
pub mod multipart;
pub mod open;
pub mod pack;
pub mod prints;
pub mod second;
pub mod stream;
pub mod vault;

pub use crypto::KdfParams;
pub use error::{Error, Result};
pub use stream::{ObjectId, ObjectKind, ObjectReader};
pub use vault::{Access, Converted, Encrypted, Incoming, PlainFile, RecoveryPhrase, Vault, is_vault, read_header};
