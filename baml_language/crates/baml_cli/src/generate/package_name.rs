use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use baml_sdkgen_types::{
    DEFAULT_PACKAGE_NAME, GENERATED_GITIGNORE, OutputType, is_generated_output_directory,
    is_safe_portable_segment,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PackageNameError {
    Unsupported,
    Invalid(&'static str),
}

pub(super) fn validate(output_type: OutputType, name: &str) -> Result<(), PackageNameError> {
    let (valid, expected) = match output_type {
        OutputType::PythonPydantic | OutputType::PythonPydanticV1 => return validate_python(name),
        OutputType::Go => (
            sdkgen_go::is_valid_package_name(name),
            "expected a Go package name (`[a-z][a-z0-9_]*`) that is not a Go keyword, a name \
             the generated code imports under, `internal`, `vendor`, `testdata`, or a reserved \
             Windows file name",
        ),
        OutputType::Rust => (
            sdkgen_rust::is_valid_crate_name(name),
            "expected a Rust crate name (`[a-z_][a-z0-9_]*`) that is not a keyword, a sysroot \
             crate, a crate the SDK depends on (`baml_bridge`, `baml_rs`, `serde`), or a \
             reserved Windows file name",
        ),
        OutputType::TypescriptNode | OutputType::TypescriptWeb => (
            is_directory_name(name),
            "expected a single directory name of ASCII letters, digits, `_` and `-` that is not \
             a reserved Windows file name",
        ),
        OutputType::Swift | OutputType::Java | OutputType::Cpp | OutputType::CSharp => {
            return Err(PackageNameError::Unsupported);
        }
    };
    if valid && is_safe_portable_segment(name) {
        Ok(())
    } else {
        Err(PackageNameError::Invalid(expected))
    }
}

fn is_directory_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(super) fn relative_directory(output_type: OutputType, package_name: Option<&str>) -> PathBuf {
    let name = package_name.unwrap_or(DEFAULT_PACKAGE_NAME);
    match output_type {
        OutputType::PythonPydantic | OutputType::PythonPydanticV1 => name.split('.').collect(),
        _ => PathBuf::from(name),
    }
}

const DISPOSABLE_ENTRIES: &[&str] = &["__pycache__", ".DS_Store", "Thumbs.db"];

pub(super) fn ensure_claimable(generator: &str, directory: &Path) -> Result<()> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", directory.display()));
        }
    };
    let mut foreign = None;
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read {}", directory.display()))?;
        let name = entry.file_name();
        if !DISPOSABLE_ENTRIES
            .iter()
            .any(|disposable| name == *disposable)
            && !is_generated_gitignore(&name, &entry.path())
        {
            foreign = Some(name);
            break;
        }
    }
    let Some(foreign) = foreign else {
        return Ok(());
    };
    if is_generated_output_directory(directory)? {
        return Ok(());
    }
    anyhow::bail!(
        "refusing to generate `{generator}` into {}: it already contains `{}`, and `baml \
         generate` did not create the directory. Generating would overwrite files there and \
         git-ignore the whole directory. Set `package_name` to a name that does not collide with \
         your own code, or empty the directory first.",
        directory.display(),
        foreign.to_string_lossy()
    )
}

fn is_generated_gitignore(name: &std::ffi::OsStr, path: &Path) -> bool {
    name == ".gitignore"
        && path.is_file()
        && fs::read(path).is_ok_and(|contents| contents == GENERATED_GITIGNORE.as_bytes())
}

pub(super) fn superseded_default_output(
    output_root: &Path,
    destinations: &[PathBuf],
) -> Option<PathBuf> {
    let previous = output_root.join(DEFAULT_PACKAGE_NAME);
    let resolved = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let resolved_previous = resolved(&previous);
    (!destinations.iter().any(|destination| {
        destination.starts_with(&previous) || resolved(destination).starts_with(&resolved_previous)
    }) && is_generated_output_directory(&previous).unwrap_or(false))
    .then_some(previous)
}

fn validate_python(name: &str) -> Result<(), PackageNameError> {
    if !name.split('.').all(|segment| {
        is_ascii_identifier(segment)
            && !PYTHON_KEYWORDS.contains(&segment)
            && is_safe_portable_segment(segment)
    }) {
        return Err(PackageNameError::Invalid(
            "expected a dotted Python import path such as `my_app._generated`; each segment must \
             be an ASCII identifier that is not a Python keyword or a reserved Windows file name",
        ));
    }
    if name
        .split('.')
        .next()
        .is_some_and(|top| PYTHON_RUNTIME_PACKAGES.contains(&top))
    {
        return Err(PackageNameError::Invalid(
            "the top-level package would shadow the BAML Python runtime or one of its \
             dependencies (`baml_bridge`, `google`, `pydantic`, `pydantic_core`, \
             `typing_extensions`); choose a package outside them",
        ));
    }
    if name.split('.').next().is_some_and(|top| {
        PYTHON_STDLIB_MODULES
            .split_whitespace()
            .any(|module| module == top)
    }) {
        return Err(PackageNameError::Invalid(
            "the top-level package would shadow a Python standard-library module, which the \
             generated SDK and the BAML runtime import; choose a package outside the standard \
             library",
        ));
    }
    Ok(())
}

const PYTHON_RUNTIME_PACKAGES: &[&str] = &[
    "baml_bridge",
    "google",
    "pydantic",
    "pydantic_core",
    "typing_extensions",
];

const PYTHON_STDLIB_MODULES: &str = "\
    __future__ abc antigravity argparse array ast asyncio atexit base64 bdb binascii bisect \
    builtins bz2 cProfile calendar cmath cmd code codecs codeop collections colorsys compileall \
    concurrent configparser contextlib contextvars copy copyreg csv ctypes curses dataclasses \
    datetime dbm decimal difflib dis doctest email encodings ensurepip enum errno faulthandler \
    fcntl filecmp fileinput fnmatch fractions ftplib functools gc genericpath getopt getpass \
    gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib importlib \
    inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox marshal \
    math mimetypes mmap modulefinder msvcrt multiprocessing netrc nt ntpath nturl2path numbers \
    opcode operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib \
    posix posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc pydoc_data pyexpat \
    queue quopri random re readline reprlib resource rlcompleter runpy sched secrets select \
    selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 sre_compile \
    sre_constants sre_parse ssl stat statistics string stringprep struct subprocess symtable sys \
    sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading time timeit \
    tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo types \
    typing unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg \
    winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo";

fn is_ascii_identifier(segment: &str) -> bool {
    let mut chars = segment.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use baml_sdkgen_types::{
        GENERATED_GITIGNORE, GeneratedOutputFile, OutputType, write_generated_output,
    };

    use super::{
        PackageNameError, ensure_claimable, relative_directory, superseded_default_output, validate,
    };

    #[test]
    fn python_accepts_dotted_import_paths() {
        for output_type in [OutputType::PythonPydantic, OutputType::PythonPydanticV1] {
            for valid in [
                "alien_sdk",
                "alien_sdk._generated",
                "_a.B9.c_",
                "match.type",
            ] {
                assert_eq!(validate(output_type, valid), Ok(()), "{valid}");
            }
        }
    }

    #[test]
    fn python_rejects_malformed_paths_keywords_the_runtime_and_the_standard_library() {
        for invalid in [
            "",
            ".",
            "a.",
            ".a",
            "a..b",
            "9a",
            "a-b",
            "a/b",
            "a b",
            "pàckage",
            "class",
            "a.import",
            "None",
            "baml_bridge",
            "baml_bridge.generated",
            "pydantic",
            "pydantic_core.sdk",
            "typing_extensions",
            "google.sdk",
            "typing",
            "json.sdk",
            "asyncio",
            "__future__",
            "con.sdk",
            "my_app.aux",
            "my_app.COM1",
        ] {
            assert!(
                matches!(
                    validate(OutputType::PythonPydantic, invalid),
                    Err(PackageNameError::Invalid(_))
                ),
                "accepted {invalid:?}"
            );
        }
        for nested in [
            "my_app.baml_bridge",
            "my_app.pydantic",
            "my_app.google",
            "my_app.typing",
            "my_app.json",
        ] {
            assert_eq!(
                validate(OutputType::PythonPydantic, nested),
                Ok(()),
                "{nested}"
            );
        }
    }

    #[test]
    fn go_rust_and_typescript_accept_their_own_kind_of_name() {
        let accepts = |output_type, name| validate(output_type, name) == Ok(());
        for valid in ["alien_api", "sdk2", "baml_sdk"] {
            assert!(accepts(OutputType::Go, valid), "{valid}");
            assert!(accepts(OutputType::Rust, valid), "{valid}");
            assert!(accepts(OutputType::TypescriptNode, valid), "{valid}");
        }
        assert!(accepts(OutputType::Rust, "_private"));
        assert!(!accepts(OutputType::Go, "_private"));
        for (output_type, invalid) in [
            (OutputType::Go, "alien-api"),
            (OutputType::Go, "Alien"),
            (OutputType::Go, "func"),
            (OutputType::Go, "main"),
            (OutputType::Go, "context"),
            (OutputType::Go, "alien.api"),
            (OutputType::Rust, "alien-api"),
            (OutputType::Rust, "type"),
            (OutputType::Rust, "std"),
            (OutputType::Rust, "baml_bridge"),
            (OutputType::Rust, "baml_rs"),
            (OutputType::TypescriptNode, "a/b"),
            (OutputType::TypescriptNode, "a.b"),
            (OutputType::TypescriptWeb, ".."),
            (OutputType::TypescriptWeb, ""),
            (OutputType::TypescriptWeb, "a b"),
            (OutputType::Go, "con"),
            (OutputType::Go, "com1"),
            (OutputType::Rust, "nul"),
            (OutputType::Rust, "lpt9"),
            (OutputType::TypescriptNode, "CON"),
            (OutputType::TypescriptWeb, "aux"),
        ] {
            assert!(
                matches!(
                    validate(output_type, invalid),
                    Err(PackageNameError::Invalid(_))
                ),
                "{output_type} accepted {invalid:?}"
            );
        }
        assert!(accepts(OutputType::TypescriptWeb, "My-SDK_2"));
    }

    #[test]
    fn targets_without_package_name_support_reject_it() {
        for output_type in [
            OutputType::Swift,
            OutputType::Java,
            OutputType::Cpp,
            OutputType::CSharp,
        ] {
            assert_eq!(
                validate(output_type, "baml_sdk"),
                Err(PackageNameError::Unsupported),
                "{output_type}"
            );
        }
    }

    #[test]
    fn directories_default_to_baml_sdk_and_nest_python_import_paths() {
        for &output_type in OutputType::all() {
            assert_eq!(
                relative_directory(output_type, None),
                PathBuf::from("baml_sdk")
            );
        }
        assert_eq!(
            relative_directory(OutputType::PythonPydantic, Some("alien_sdk._generated")),
            PathBuf::from("alien_sdk").join("_generated")
        );
        assert_eq!(
            relative_directory(OutputType::PythonPydanticV1, Some("pkg")),
            PathBuf::from("pkg")
        );
        for output_type in [
            OutputType::Go,
            OutputType::Rust,
            OutputType::TypescriptNode,
            OutputType::TypescriptWeb,
        ] {
            assert_eq!(
                relative_directory(output_type, Some("alien_api")),
                PathBuf::from("alien_api")
            );
        }
    }

    #[test]
    fn guard_allows_missing_empty_and_previously_generated_directories() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing");
        ensure_claimable("py", &missing).unwrap();

        let empty = directory.path().join("empty");
        fs::create_dir(&empty).unwrap();
        ensure_claimable("py", &empty).unwrap();

        let leftovers = directory.path().join("leftovers");
        fs::create_dir_all(leftovers.join("__pycache__")).unwrap();
        fs::write(leftovers.join(".DS_Store"), "").unwrap();
        ensure_claimable("py", &leftovers).unwrap();

        let owned = directory.path().join("owned");
        write_generated_output(
            &owned,
            vec![GeneratedOutputFile::new("__init__.py", "x = 1\n")],
        )
        .unwrap();
        ensure_claimable("py", &owned).unwrap();
    }

    #[test]
    fn guard_allows_a_directory_holding_only_the_generated_gitignore() {
        let directory = tempfile::tempdir().unwrap();
        let cloned = directory.path().join("cloned");
        fs::create_dir(&cloned).unwrap();
        fs::write(cloned.join(".gitignore"), GENERATED_GITIGNORE).unwrap();
        ensure_claimable("py", &cloned).unwrap();
    }

    #[test]
    fn guard_refuses_a_gitignore_baml_did_not_write() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("alien_sdk");
        fs::create_dir(&package).unwrap();
        fs::write(package.join(".gitignore"), "*.pyc\n").unwrap();

        let error = ensure_claimable("py", &package).unwrap_err().to_string();

        assert!(error.contains("already contains `.gitignore`"), "{error}");
    }

    #[test]
    fn guard_refuses_a_directory_of_hand_written_files() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("alien_sdk");
        fs::create_dir(&package).unwrap();
        fs::write(package.join("__init__.py"), "# mine\n").unwrap();

        let error = ensure_claimable("py", &package).unwrap_err().to_string();

        assert!(error.contains("refusing to generate `py` into"), "{error}");
        assert!(error.contains(&package.display().to_string()), "{error}");
        assert!(error.contains("already contains `__init__.py`"), "{error}");
        assert!(error.contains("Set `package_name`"), "{error}");
        assert_eq!(
            fs::read_to_string(package.join("__init__.py")).unwrap(),
            "# mine\n"
        );
    }

    #[test]
    fn superseded_output_requires_an_owned_default_directory_outside_the_new_one() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let renamed = root.join("alien_sdk").join("_generated");
        assert_eq!(
            superseded_default_output(root, std::slice::from_ref(&renamed)),
            None
        );

        fs::create_dir(root.join("baml_sdk")).unwrap();
        fs::write(root.join("baml_sdk").join("notes.txt"), "mine").unwrap();
        assert_eq!(
            superseded_default_output(root, std::slice::from_ref(&renamed)),
            None
        );
        fs::remove_dir_all(root.join("baml_sdk")).unwrap();

        write_generated_output(
            &root.join("baml_sdk"),
            vec![GeneratedOutputFile::new("__init__.py", "x = 1\n")],
        )
        .unwrap();
        assert_eq!(
            superseded_default_output(root, std::slice::from_ref(&renamed)),
            Some(root.join("baml_sdk"))
        );
        assert_eq!(
            superseded_default_output(root, &[root.join("baml_sdk")]),
            None
        );
        assert_eq!(
            superseded_default_output(root, &[root.join("baml_sdk").join("inner")]),
            None
        );
        assert_eq!(
            superseded_default_output(root, &[renamed.clone(), root.join("baml_sdk")]),
            None
        );
        fs::create_dir(root.join("alien_sdk")).unwrap();
        let aliased = root.join("alien_sdk").join("..").join("baml_sdk");
        assert_eq!(superseded_default_output(root, &[renamed, aliased]), None);
    }
}
