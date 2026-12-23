//! The parts of std that only the system can do: files, directories and
//! standard input. Each is a `rust function` of `support/os.baml`, with its
//! body here, so an error has the kind and the message std gives it.

use crate::cx::Cx;
use crate::shim::Spec;
use charon_lib::ast::ItemId;

/// The types BAML holds as handles of `rstd`, with their Rust paths.
const HANDLES: [(&str, &str, &str); 2] = [
    ("std::fs::File", "File", "::std::fs::File"),
    ("std::fs::ReadDir", "ReadDir", "::std::fs::ReadDir"),
];

/// The class of `rstd` that the std type `id` is a handle of. A `ReadDir` is
/// an iterator over one.
pub(crate) fn handle(cx: &Cx, id: impl Into<ItemId>) -> Option<&'static str> {
    let id = id.into();
    (matches!(id, ItemId::Type(_)) && cx.item_key(id) == "std::fs::File").then_some("File")
}

/// The Rust path of the type that the handle `class` holds.
pub(crate) fn path(class: &str) -> Option<&'static str> {
    let mut all = HANDLES.iter();
    all.find(|(_, c, _)| *c == class).map(|(.., path)| *path)
}

pub(crate) const THROWN: &str =
    ".map_err(|e| crate::port_bindings::Throws::Error(crate::port_io::given(&e)))";

/// Adds the bodies of `support/os.baml` to `spec`.
pub(crate) fn fill(spec: &mut Spec) {
    for (_, class, path) in HANDLES {
        let held = format!("::std::sync::Mutex<::core::option::Option<{path}>>");
        let def = format!("pub struct {class}(pub {held});");
        spec.types.insert(format!("rstd::{class}"), def);
    }
    let bodies = [
        (
            "os_open",
            "::std::fs::File::open(&__p0).map(|f| crate::port_os::handle(f, crate::port_handles::rstd::File))",
        ),
        (
            "os_open_with",
            "crate::port_os::open_with(&__p0, &__p1).map(|f| crate::port_os::handle(f, crate::port_handles::rstd::File))",
        ),
        (
            "os_read",
            "crate::port_os::with(&__p0.0, |f| crate::port_os::read(f, __p1))",
        ),
        (
            "os_write",
            "crate::port_os::with(&__p0.0, |f| ::std::io::Write::write(f, &__p1)).map(|n| crate::port_bindings::BigInt::from_i128(n as i128))",
        ),
        (
            "os_file_metadata",
            "crate::port_os::with(&__p0.0, |f| f.metadata().map(|m| crate::port_os::metadata(&m)))",
        ),
        (
            "os_metadata",
            "if __p1 { ::std::fs::metadata(&__p0) } else { ::std::fs::symlink_metadata(&__p0) }.map(|m| crate::port_os::metadata(&m))",
        ),
        (
            "os_read_dir",
            "::std::fs::read_dir(&__p0).map(|d| crate::port_os::handle(d, crate::port_handles::rstd::ReadDir))",
        ),
        (
            "os_absolute",
            "if __p1 { ::std::fs::canonicalize(&__p0) } else { ::std::path::absolute(&__p0) }.map(|p| crate::port_shim::os_text(&p))",
        ),
        ("os_next_entry", "crate::port_os::next_entry(&__p0.0)"),
        ("os_write_file", "::std::fs::write(&__p0, __p1.to_vec())"),
        (
            "os_read_file",
            "::std::fs::read(&__p0).map(|b| crate::port_bindings::BamlBytes::from_slice(&b))",
        ),
        (
            "os_create_dir",
            "if __p1 { ::std::fs::create_dir_all(&__p0) } else { ::std::fs::create_dir(&__p0) }",
        ),
        (
            "os_remove",
            "match &*__p1 { \"file\" => ::std::fs::remove_file(&__p0), \"dir\" => ::std::fs::remove_dir(&__p0), _ => ::std::fs::remove_dir_all(&__p0) }",
        ),
        (
            "os_link",
            "match &*__p2 { \"rename\" => ::std::fs::rename(&__p0, &__p1), \"hard_link\" => ::std::fs::hard_link(&__p0, &__p1), _ => crate::port_os::symlink(&__p0, &__p1) }",
        ),
        ("os_set_mode", "crate::port_os::set_mode(&__p0, __p1)"),
        (
            "os_stdin_read",
            "crate::port_os::read(&mut ::std::io::stdin().lock(), __p0)",
        ),
    ];
    let plain = [
        (
            "os_close",
            "*__p0.0.lock().expect(\"handle poisoned\") = None;",
        ),
        (
            "os_args",
            "::std::env::args_os().map(|a| crate::port_shim::os_text(&a)).collect()",
        ),
        (
            "os_temp_dir",
            "crate::port_shim::os_text(&::std::env::temp_dir())",
        ),
        (
            "os_error",
            "crate::port_io::given(&::std::io::Error::from_raw_os_error(i32::try_from(__p0).expect(\"an error code\")))",
        ),
    ];
    for (name, body) in plain {
        spec.functions.insert(format!("rstd.{name}"), body.into());
    }
    for (name, body) in bodies {
        let body = format!("let __r = {body};\n__r{THROWN}");
        spec.functions.insert(format!("rstd.{name}"), body);
    }
}

/// The prelude of a crate with those bodies.
pub(crate) const PRELUDE: &str = r#"
#[doc(hidden)]
pub mod port_os {
    use ::std::io;
    use ::std::sync::Mutex;

    /// The handle that `class` makes of `value`.
    pub fn handle<T, H>(value: T, class: impl FnOnce(Mutex<Option<T>>) -> H) -> ::std::sync::Arc<H> {
        ::std::sync::Arc::new(class(Mutex::new(Some(value))))
    }

    /// What `f` gives for the value in `handle`.
    pub fn with<T, R>(handle: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> R) -> R {
        let mut held = handle.lock().expect("handle poisoned");
        f(held.as_mut().expect("handle was moved"))
    }

    pub fn read(from: &mut impl io::Read, limit: i64) -> io::Result<crate::port_bindings::BamlBytes> {
        let mut buf = vec![0; usize::try_from(limit).expect("a length")];
        let n = from.read(&mut buf)?;
        Ok(crate::port_bindings::BamlBytes::from_slice(&buf[..n]))
    }

    /// Opens `path` with the options whose names `to` has.
    pub fn open_with(path: &str, to: &str) -> io::Result<::std::fs::File> {
        let is = |name| to.split(' ').any(|n| n == name);
        ::std::fs::OpenOptions::new()
            .read(is("read"))
            .write(is("write"))
            .append(is("append"))
            .truncate(is("truncate"))
            .create(is("create"))
            .create_new(is("create_new"))
            .open(path)
    }

    pub fn symlink(from: &str, to: &str) -> io::Result<()> {
        #[cfg(unix)]
        return ::std::os::unix::fs::symlink(from, to);
        #[cfg(not(unix))]
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn set_mode(path: &str, mode: i64) -> io::Result<()> {
        #[cfg(unix)]
        {
            use ::std::os::unix::fs::PermissionsExt;
            let mode = u32::try_from(mode).expect("a mode");
            ::std::fs::set_permissions(path, ::std::fs::Permissions::from_mode(mode))
        }
        #[cfg(not(unix))]
        Err(io::ErrorKind::Unsupported.into())
    }

    fn kind(t: ::std::fs::FileType) -> crate::port_bindings::BamlStr {
        #[cfg(unix)]
        {
            use ::std::os::unix::fs::FileTypeExt;
            for (is, kind) in [
                (t.is_fifo(), "fifo"),
                (t.is_socket(), "socket"),
                (t.is_char_device(), "char_device"),
                (t.is_block_device(), "block_device"),
            ] {
                if is {
                    return kind.into();
                }
            }
        }
        let kind = if t.is_dir() {
            "dir"
        } else if t.is_symlink() {
            "symlink"
        } else if t.is_file() {
            "file"
        } else {
            "other"
        };
        kind.into()
    }

    fn big(n: u64) -> crate::port_bindings::BigInt {
        crate::port_bindings::BigInt::from_i128(n.into())
    }

    fn time(t: io::Result<::std::time::SystemTime>) -> Option<crate::port_bindings::baml::time::Instant> {
        let _nanoseconds = crate::port_shim::system_time_ns(t.ok()?);
        Some(crate::port_bindings::baml::time::Instant { _nanoseconds })
    }

    pub fn metadata(m: &::std::fs::Metadata) -> crate::port_bindings::root::rstd::Metadata {
        #[cfg(unix)]
        let (dev, ino, mode) = {
            use ::std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.mode().into())
        };
        #[cfg(not(unix))]
        let (dev, ino, mode) = (0, 0, 0);
        crate::port_bindings::root::rstd::Metadata {
            kind: kind(m.file_type()),
            len: big(m.len()),
            dev: big(dev),
            ino: big(ino),
            mode: big(mode),
            modified: time(m.modified()),
            accessed: time(m.accessed()),
            created: time(m.created()),
        }
    }

    pub fn next_entry(
        dir: &Mutex<Option<::std::fs::ReadDir>>,
    ) -> io::Result<Option<crate::port_bindings::root::rstd::DirEntry>> {
        let mut held = dir.lock().expect("handle poisoned");
        let Some(entry) = held.as_mut().and_then(Iterator::next) else {
            *held = None;
            return Ok(None);
        };
        let entry = entry?;
        #[cfg(unix)]
        let ino = ::std::os::unix::fs::DirEntryExt::ino(&entry);
        #[cfg(not(unix))]
        let ino = 0;
        Ok(Some(crate::port_bindings::root::rstd::DirEntry {
            path: crate::port_shim::os_text(&entry.path()),
            name: crate::port_shim::os_text(&entry.file_name()),
            kind: kind(entry.file_type()?),
            ino: big(ino),
        }))
    }
}
"#;
