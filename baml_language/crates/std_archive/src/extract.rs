//! Writes the members of an archive to a folder.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use std_rawfs::{Attributes, Error, FileKind, Fs, Open, Result};

use crate::{
    bindings::archive::Format,
    paths::{ArchivePaths, ROOT},
    scan::{Bodies, Kind, scan},
};

/// How much of a file to hold in memory.
const CHUNK: usize = 256 * 1024;

pub(crate) async fn extract(fs: &Fs, data: &[u8], format: Format, destination: &str) -> Result<()> {
    let destination = empty_dir(fs, destination).await?;

    // The whole archive is checked before any of it is written.
    let mut members = Vec::new();
    let paths = scan(data, format, |member, _| {
        // Links and special files are left out.
        if matches!(member.kind, Kind::Dir | Kind::File) {
            members.push((
                member.node,
                (member.kind == Kind::File).then_some((
                    member.body,
                    Attributes {
                        mode: member.mode.map(|mode| mode & 0o777),
                        modified_ms: member.modified_ms,
                    },
                )),
            ));
        }
        Ok(())
    })
    .map_err(Error::other)?;

    let mut folders = Folders {
        fs,
        destination,
        paths,
        created: HashSet::from([ROOT]),
    };
    let mut bodies = Bodies::new(data);
    let mut chunk = vec![0; CHUNK];
    for (node, file) in members {
        let Some((body, attributes)) = file else {
            folders.create(node).await?;
            continue;
        };
        folders.create(folders.paths.parent(node)).await?;
        let path = folders.path(node);
        let context = |e: Error| e.context(format_args!("Failed to extract '{}'", path.display()));
        let read_error = |e: std::io::Error| context(Error::other(e.to_string()));

        // Exclusive, so that neither a symlink planted meanwhile nor a name
        // that differs only in case can redirect or overwrite anything.
        let how = Open {
            write: true,
            create_new: true,
            ..Open::default()
        };
        let output = fs.open(&path, how).await.map_err(context)?;
        bodies.start(body).map_err(read_error)?;
        loop {
            let n = bodies.read(&mut chunk).map_err(read_error)?;
            if n == 0 {
                break;
            }
            output.write_all(&chunk[..n]).await.map_err(context)?;
        }
        output.set_attributes(attributes).await.map_err(context)?;
        output.close().await.map_err(context)?;
    }
    Ok(())
}

/// Creates `destination` if it is missing, and checks that it is an empty
/// folder and not a symlink to one.
async fn empty_dir(fs: &Fs, destination: &str) -> Result<PathBuf> {
    if destination.is_empty() {
        return Err(Error::other("Archive destination path cannot be empty"));
    }
    // Without a trailing separator, which would make `stat` follow a symlink.
    let path = fs.clean(destination).await?;
    let is_bare_drive = matches!(path.as_os_str().as_encoded_bytes(), [_, b':']);
    if is_bare_drive && fs.is_windows(destination).await? {
        return Err(Error::other(format!(
            "Archive destination `{destination}` must not be a bare drive-relative path"
        )));
    }
    let context = |e: Error| {
        e.context(format_args!(
            "Failed to create archive destination '{destination}'"
        ))
    };
    fs.create_dir(&path, true).await.map_err(context)?;
    if fs.stat(&path, false).await.map_err(context)?.kind != FileKind::Dir
        || !fs.read_dir(&path).await.map_err(context)?.is_empty()
    {
        return Err(Error::other(
            "Archive destination must be an empty directory, not a symlink",
        ));
    }
    Ok(path)
}

struct Folders<'a> {
    fs: &'a Fs,
    destination: PathBuf,
    paths: ArchivePaths,
    created: HashSet<usize>,
}

impl Folders<'_> {
    fn path(&self, node: usize) -> PathBuf {
        self.paths.path_in(Path::new(&self.destination), node)
    }

    /// Creates a folder and those above it, once each.
    async fn create(&mut self, mut node: usize) -> Result<()> {
        if self.created.contains(&node) {
            return Ok(());
        }
        let path = self.path(node);
        self.fs.create_dir(&path, true).await.map_err(|e| {
            e.context(format_args!(
                "Failed to create directory '{}'",
                path.display()
            ))
        })?;
        while self.created.insert(node) {
            node = self.paths.parent(node);
        }
        Ok(())
    }
}
