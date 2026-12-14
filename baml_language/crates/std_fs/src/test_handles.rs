//! Handle types of native test builds, which compile both backends. Each
//! handle wraps the handle of the backend that created it and forwards the
//! binding methods to it.

#![allow(clippy::used_underscore_items)]

use crate::{
    bindings::{
        OwnedThrow,
        errors::Io,
        fs::{File::SeekFromError, Whence},
    },
    os, vfs,
};

pub enum File {
    Os(os::fs::File),
    Vfs(vfs::fs::File),
}

pub enum Lock {
    Os(os::fs::Lock),
    Vfs(vfs::fs::Lock),
}

impl From<os::fs::File> for File {
    fn from(file: os::fs::File) -> Self {
        Self::Os(file)
    }
}

impl From<vfs::fs::File> for File {
    fn from(file: vfs::fs::File) -> Self {
        Self::Vfs(file)
    }
}

impl From<os::fs::Lock> for Lock {
    fn from(lock: os::fs::Lock) -> Self {
        Self::Os(lock)
    }
}

impl From<vfs::fs::Lock> for Lock {
    fn from(lock: vfs::fs::Lock) -> Self {
        Self::Vfs(lock)
    }
}

impl crate::bindings::fs::File::Rust for File {
    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        match self {
            Self::Os(f) => f._read(limit).await,
            Self::Vfs(f) => f._read(limit).await,
        }
    }

    async fn _bytes(&self) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        match self {
            Self::Os(f) => f._bytes().await,
            Self::Vfs(f) => f._bytes().await,
        }
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self {
            Self::Os(f) => f.close().await,
            Self::Vfs(f) => f.close().await,
        }
    }

    async fn seek_from(&self, whence: Whence, offset: i64) -> Result<i64, SeekFromError> {
        match self {
            Self::Os(f) => f.seek_from(whence, offset).await,
            Self::Vfs(f) => f.seek_from(whence, offset).await,
        }
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        match self {
            Self::Os(f) => f._write_some(data).await,
            Self::Vfs(f) => f._write_some(data).await,
        }
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self {
            Self::Os(f) => f._flush().await,
            Self::Vfs(f) => f._flush().await,
        }
    }
}

impl crate::bindings::fs::Lock::Rust for Lock {
    async fn close(&self) {
        match self {
            Self::Os(l) => l.close().await,
            Self::Vfs(l) => l.close().await,
        }
    }
}
