//! The text `baml port` passes from its Rust driver to the CLI: the BAML
//! files of a port, each started by a marker comment naming its path under
//! `baml_src`. The driver joins and the CLI splits; each is compiled with
//! this module and uses its own half.
#![allow(dead_code)]

use std::path::PathBuf;

const MARKER: &str = "// baml-port-file: ";

/// Where a port with no marker (one file) is written.
pub const DEFAULT: &str = "ported.baml";

/// `files` as one text. A comment starts each file, so the text is also
/// one valid BAML file.
pub fn join(files: impl IntoIterator<Item = (String, String)>) -> String {
    let mut out = String::new();
    for (path, text) in files {
        out.push_str(MARKER);
        out.push_str(&path);
        out.push('\n');
        out.push_str(&text);
    }
    out
}

/// The files of `text`, which is one file without a marker.
pub fn split(text: &str) -> Vec<(PathBuf, String)> {
    if !text.starts_with(MARKER) {
        return vec![(PathBuf::from(DEFAULT), text.to_string())];
    }
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        match line.strip_prefix(MARKER) {
            Some(path) => files.push((PathBuf::from(path.trim_end()), String::new())),
            None => files
                .last_mut()
                .expect("text starts with a marker")
                .1
                .push_str(line),
        }
    }
    files
}
