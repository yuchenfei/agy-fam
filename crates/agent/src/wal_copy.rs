use crate::{Error, Result};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileStamp {
    pub len: u64,
    pub modified: SystemTime,
    #[cfg(unix)]
    pub identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
    #[cfg(windows)]
    pub identity: u64,
}

impl FileStamp {
    pub fn read(path: &Path) -> std::io::Result<Option<Self>> {
        match fs::metadata(path) {
            Ok(meta) => Self::from_metadata(&meta).map(Some),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn from_metadata(meta: &fs::Metadata) -> std::io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        if !meta.is_file() {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "expected a regular file",
            ));
        }
        Ok(Self {
            len: meta.len(),
            modified: meta.modified()?,
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino()),
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
            #[cfg(windows)]
            identity: meta.creation_time(),
        })
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub struct WalSnapshot {
    // Rust drops fields in declaration order. Close SQLite before deleting its files.
    connection: Connection,
    _directory: tempfile::TempDir,
}

impl WalSnapshot {
    pub fn open(source: &Path) -> Result<Self> {
        let wal = sidecar(source, "-wal");
        let journal = sidecar(source, "-journal");
        for attempt in 0..3 {
            let directory = tempfile::tempdir()?;
            let copy = directory.path().join("snapshot.db");
            let copied_wal = sidecar(&copy, "-wal");
            reject_journal(&journal)?;
            let db_stamp = FileStamp::read(source)?
                .ok_or_else(|| std::io::Error::from(ErrorKind::NotFound))?;
            let wal_stamp = FileStamp::read(&wal)?;
            let copied = (|| -> std::io::Result<bool> {
                let db_len = fs::copy(source, &copy)?;
                let wal_matches = if let Some(stamp) = wal_stamp {
                    fs::copy(&wal, &copied_wal)? == stamp.len
                } else {
                    true
                };
                Ok(db_len == db_stamp.len && wal_matches)
            })();
            reject_journal(&journal)?;
            let stable =
                FileStamp::read(source)? == Some(db_stamp) && FileStamp::read(&wal)? == wal_stamp;
            match copied {
                Ok(true) if stable => {
                    let connection =
                        Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                    connection.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
                    return Ok(Self {
                        connection,
                        _directory: directory,
                    });
                }
                Err(err) if stable && attempt == 2 => return Err(err.into()),
                _ => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
        Err(Error::Invalid(
            "SQLite source changed while copying its database and WAL",
        ))
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }
}

fn reject_journal(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::Invalid("SQLite rollback journal is present")),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}
