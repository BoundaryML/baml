use std::{
    future::Future,
    io::Cursor,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use crate::{
    ArchivePaths, ArchivePlatform,
    bindings::{OwnedThrow, archive::Format, errors::Io},
    io_err, unique_archive_path, zip_is_regular,
};

pub(crate) struct Os;

impl ArchivePlatform for Os {
    const MAX_PATH_METADATA_BYTES: Option<usize> = None;
    const MAX_EXPANDED_BYTES: Option<usize> = None;
    type TarReader<'a> = flate2::read::GzDecoder<Cursor<&'a [u8]>>;

    fn tar_reader(data: &[u8]) -> Self::TarReader<'_> {
        flate2::read::GzDecoder::new(Cursor::new(data))
    }

    async fn run_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        BlockingFuture::spawn(work).await
    }

    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::run_blocking(move || {
            let suffix = format.as_str();
            let dest = PathBuf::from(destination);
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            if std::fs::symlink_metadata(&dest)
                .map_err(|e| e.to_string())?
                .file_type()
                .is_symlink()
                || std::fs::read_dir(&dest)
                    .map_err(|e| e.to_string())?
                    .next()
                    .is_some()
            {
                return Err(
                    "Archive destination must be an empty directory, not a symlink".to_owned(),
                );
            }
            extract_archive(&data, suffix, &dest)
        })
        .await
        .map_err(io_err)
    }
}

struct BlockingFuture<T> {
    state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
}

impl<T: Send + 'static> BlockingFuture<T> {
    fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            let result = work();
            let waker = {
                let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                guard.0 = Some(result);
                guard.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Self { state }
    }
}

impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(val) = guard.0.take() {
            Poll::Ready(val)
        } else {
            guard.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

fn extract_archive(data: &[u8], format: &str, dest: &Path) -> Result<(), String> {
    let mut seen = ArchivePaths::new(Os::MAX_PATH_METADATA_BYTES);
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)?;
            let out = dest.join(path);
            if file.is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if zip_is_regular(file.unix_mode()) {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut output = std::fs::File::create(&out).map_err(|e| e.to_string())?;
                std::io::copy(&mut file, &mut output).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                if let Some(mode) = file.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                        .map_err(|e| e.to_string())?;
                }
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let out = dest.join(path);
            if entry.header().entry_type().is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                entry.unpack(out).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}
