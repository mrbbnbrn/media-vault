use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("wrong password or recovery key")]
    WrongKey,

    #[error("this vault has no password; it opens without one")]
    NoPassword,

    #[error("invalid recovery phrase: {0}")]
    BadRecoveryPhrase(String),

    #[error("data is damaged or has been tampered with ({0})")]
    Corrupt(String),

    #[error("not a Media Vault folder: {0}")]
    NotAVault(PathBuf),

    #[error("a vault already exists at {0}")]
    AlreadyExists(PathBuf),

    #[error("this vault uses format version {0}, which this program does not understand")]
    UnsupportedVersion(u32),

    #[error("{0} is the second copy of a vault")]
    SecondCopy(PathBuf),

    #[error("{0} isn't the second copy of this vault any more")]
    NotItsCopy(PathBuf),

    #[error("not enough free space: {need} bytes are needed, {free} are free")]
    NoSpace { need: u64, free: u64 },

    #[error("a file of {0} bytes is too big for this drive")]
    FileTooBig(u64),

    #[error("{0} files still have to go into a pack file first")]
    Waiting(usize),

    /// An older library was upgraded (in memory), and nothing is saved over
    /// it before a copy of it is there (see `Vault::keep_before_upgrade`).
    #[error("the library as it was before the upgrade couldn't be kept: {0}")]
    NoWayBack(String),

    #[error("object not found: {0}")]
    NotFound(String),

    #[error("invalid argument: {0}")]
    Invalid(String),

    #[error("disk error: {0}")]
    Io(#[from] std::io::Error),

    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    /// Writing vault.json failed in a way that leaves open which one is there.
    #[error(
        "the drive stopped answering while the change was being written ({0}). It doesn't count. Should the vault not open as before later on, it did arrive: try the new password"
    )]
    HeaderUnsure(std::io::Error),

    #[error("vault header is unreadable: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    /// There was too little memory: says nothing about the data.
    pub fn is_out_of_memory(&self) -> bool {
        match self {
            Error::Db(rusqlite::Error::SqliteFailure(e, _)) => e.code == rusqlite::ErrorCode::OutOfMemory,
            Error::Io(e) => e.kind() == std::io::ErrorKind::OutOfMemory,
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<Error> for std::io::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::Io(io) => io,
            other => std::io::Error::new(std::io::ErrorKind::InvalidData, other.to_string()),
        }
    }
}
