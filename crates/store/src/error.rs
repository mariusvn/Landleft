use crate::types::Kind;
use i18n::tr;
use rusqlite::ErrorCode;
use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum Error {
    /// The file is not a landleft world.
    NotAWorld(PathBuf),
    /// Made by a later version of landleft.
    TooNew(PathBuf),
    AlreadyExists(PathBuf),
    /// More nodes than the reader accepted.
    TooManyNodes(usize),
    UserExists(String),
    /// Someone must be able to give accounts.
    LastOwner,
    /// An import only fills an empty world.
    NotEmpty,
    /// The one who asked for the import stopped it.
    Cancelled,
    /// The base of the world changed during a long reading.
    Changed,
    /// The file to import is cut short, malformed or not OpenStreetMap data.
    Unreadable(String),
    /// The file to import holds the history of its objects.
    ManyVersions(Kind, i64),
    /// Something that must hold in a world file does not.
    Damaged(String),
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotAWorld(path) => f.write_str(&tr!("{path} is not a landleft world", path = path.display())),
            Error::TooNew(path) => f.write_str(&tr!("{path} was made by a later version of landleft", path = path.display())),
            Error::AlreadyExists(path) => f.write_str(&tr!("{path} already exists", path = path.display())),
            Error::TooManyNodes(limit) => f.write_str(&tr!("more than {limit} nodes in this area", limit = limit)),
            Error::UserExists(name) => f.write_str(&tr!("there is already a user named {name}", name = name)),
            Error::LastOwner => f.write_str(tr!("the last owner must stay one: give this role to someone else first")),
            Error::NotEmpty => f.write_str(tr!("only an empty world can receive an import")),
            Error::Cancelled => f.write_str(tr!("import cancelled")),
            Error::Changed => f.write_str(tr!("the world changed meanwhile: try again")),
            Error::Unreadable(what) => f.write_str(&tr!("unreadable file: {what}", what = what)),
            Error::ManyVersions(kind, id) => f.write_str(&tr!("the file has several versions of {kind} {id}: only a file without history can be imported", kind = kind.name(), id = id)),
            Error::Damaged(what) => f.write_str(&tr!("the world file is damaged: {what}", what = what)),
            Error::Io(e) => e.fmt(f),
            Error::Sqlite(e) => match e.sqlite_error_code() {
                Some(ErrorCode::DiskFull) => f.write_str(tr!("the disk is full")),
                Some(ErrorCode::ReadOnly) => f.write_str(tr!("the file is read-only")),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => f.write_str(tr!("another program is using the file")),
                Some(ErrorCode::SystemIoFailure | ErrorCode::CannotOpen) => f.write_str(tr!("the disk does not answer")),
                _ => e.fmt(f),
            },
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        Error::Sqlite(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::Io(e)
    }
}
