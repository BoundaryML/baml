//! Keeps the `mod` lines for a package's `.rs` files in a marked part of its
//! `lib.rs`. The rest of that file belongs to the user.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt::Write as _,
    fs, io,
    ops::Range,
    path::{Component, Path, PathBuf},
};

use proc_macro2::TokenStream;
use syn::{Item, ItemMod, Meta, Token, ext::IdentExt as _, punctuated::Punctuated};

use crate::ident::rust_ident;

/// A `lib.rs` starts with both markers and nothing between them.
pub(crate) const EMPTY: &str = "\
// <baml> Written by baml. Edits in here are replaced.
// </baml>
";
const BEGIN: &str = "// <baml>";
const END: &str = "// </baml>";

pub struct ModLines {
    /// The text that `lib.rs` should have.
    pub lib_rs: String,
    /// The files that Rust does not compile, because no `mod` line leads there.
    pub unlisted: Vec<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModLinesError {
    #[error("cannot read {}", .0.display())]
    Read(PathBuf, #[source] io::Error),
    #[error(
        "{} needs one `{BEGIN}` line and one `{END}` line after it. Delete both to write the \
         `mod` lines yourself",
        .0.display()
    )]
    Markers(PathBuf),
    #[error(
        "`{}` cannot be a Rust module, because `{name}` is not a valid name in Rust",
        file.display()
    )]
    InvalidName { file: PathBuf, name: String },
}

/// Lists `files` in the `lib.rs` of the folder `source_dir`. Their paths are
/// relative to it.
///
/// Without the markers, the user writes the `mod` lines. With them, a module
/// that the user declares anyway stays theirs.
///
/// # Errors
/// If `lib.rs` cannot be read, has broken markers, or a file cannot be a module.
pub fn update_mod_lines(source_dir: &Path, files: &[PathBuf]) -> Result<ModLines, ModLinesError> {
    let path = source_dir.join("lib.rs");
    let mut lib_rs =
        fs::read_to_string(&path).map_err(|error| ModLinesError::Read(path.clone(), error))?;
    let marked = marked(&lib_rs).map_err(|Broken| ModLinesError::Markers(path))?;

    if let Some(marked) = marked {
        let outside = [&lib_rs[..marked.start], &lib_rs[marked.end..]].concat();
        // Rust reports what is wrong with a file that does not parse.
        let unchanged = |lib_rs| {
            Ok(ModLines {
                lib_rs,
                unlisted: Vec::new(),
            })
        };
        let Ok(outside) = syn::parse_file(&outside) else {
            return unchanged(lib_rs);
        };
        let by_user: HashSet<String> = modules(&outside.items)
            .map(|module| module.ident.unraw().to_string())
            .collect();
        // A `#[path]` can lead to files that the name of the module does not tell.
        let mut reached = Listed::new(source_dir);
        if !reached.add(&outside.items, Path::new(""), Path::new("")) {
            return unchanged(lib_rs);
        }
        let ours = files.iter().filter(|file| {
            let first = file.iter().next().map(Path::new).and_then(Path::file_stem);
            !reached.files.contains(*file)
                && !first.is_some_and(|name| by_user.contains(&*name.to_string_lossy()))
        });
        let mut lines = lines(ours)?;
        // Only a real difference counts, because the user may format the file.
        if declarations(&lib_rs[marked.clone()]) != declarations(&lines) {
            if lib_rs.contains("\r\n") {
                lines = lines.replace('\n', "\r\n");
            }
            lib_rs.replace_range(marked, &lines);
        }
    }

    let mut listed = Listed::new(source_dir);
    let is_complete = listed.add_file_contents(&lib_rs, Path::new(""), Path::new(""));
    let unlisted = if is_complete {
        let unlisted = files.iter().filter(|file| !listed.files.contains(*file));
        unlisted.cloned().collect()
    } else {
        Vec::new()
    };
    Ok(ModLines { lib_rs, unlisted })
}

struct Broken;

/// What is between the markers. `None` without any, or if this is not Rust.
fn marked(text: &str) -> Result<Option<Range<usize>>, Broken> {
    let mut begin = Vec::new();
    let mut end = Vec::new();
    for comment in top_level_comments(text).unwrap_or_default() {
        let start = text[..comment].rfind('\n').map_or(0, |newline| newline + 1);
        if !text[start..comment].trim().is_empty() {
            continue;
        }
        let comment = &text[comment..];
        if comment.starts_with(BEGIN) {
            let line = comment
                .find('\n')
                .map_or(comment.len(), |newline| newline + 1);
            begin.push(text.len() - comment.len() + line);
        } else if comment.starts_with(END) {
            end.push(start);
        }
    }
    match (&*begin, &*end) {
        ([], []) => Ok(None),
        (&[begin], &[end]) if begin <= end => Ok(Some(begin..end)),
        _ => Err(Broken),
    }
}

/// Where each `//` comment starts that is not inside an item or a string.
/// `None` if this is not Rust.
fn top_level_comments(text: &str) -> Option<Vec<usize>> {
    // The parser skips this mark and does not count it.
    let skipped = text.len() - text.trim_start_matches('\u{feff}').len();
    let tokens: TokenStream = text[skipped..].parse().ok()?;
    let mut comments = Vec::new();
    let mut start = skipped;
    let ends = tokens.into_iter().map(|token| {
        let token = token.span().byte_range();
        token.start + skipped..token.end + skipped
    });
    for token in ends.chain(std::iter::once(text.len()..text.len())) {
        // Only spaces and comments are between tokens. The tokens of a doc
        // comment are all in the same place.
        let mut rest = text.get(start..token.start.max(start))?;
        while !rest.is_empty() {
            let length = if rest.starts_with("//") {
                comments.push(token.start - rest.len());
                rest.find('\n').unwrap_or(rest.len())
            } else if rest.starts_with("/*") {
                block_comment_length(rest)
            } else {
                rest.chars().next().map_or(0, char::len_utf8)
            };
            rest = &rest[length..];
        }
        start = token.end.max(start);
    }
    Some(comments)
}

/// The length of the `/* */` that `text` starts with. It can have others inside.
fn block_comment_length(text: &str) -> usize {
    let mut depth = 0;
    let mut position = 0;
    while let Some(found) = text[position..].find(['/', '*']) {
        position += found;
        let rest = &text[position..];
        if rest.starts_with("/*") {
            depth += 1;
            position += 2;
        } else if rest.starts_with("*/") {
            depth -= 1;
            position += 2;
            if depth == 0 {
                return position;
            }
        } else {
            position += 1;
        }
    }
    text.len()
}

/// The `mod` lines for `files`. A file `oauth.rs` or `oauth/mod.rs` declares
/// what is in `oauth/` itself, as everywhere in Rust.
fn lines<'a>(files: impl Iterator<Item = &'a PathBuf>) -> Result<String, ModLinesError> {
    #[derive(Default)]
    struct Folder {
        files: BTreeSet<String>,
        folders: BTreeMap<String, Folder>,
    }

    fn write(folder: &Folder, depth: usize, out: &mut String) {
        let indent = "    ".repeat(depth);
        let has_own_file = |name: &String, inner: &Folder| {
            folder.files.contains(name) || inner.files.contains("mod")
        };
        let with_mod_rs = folder
            .folders
            .iter()
            .filter(|(_, f)| f.files.contains("mod"));
        let files: BTreeSet<&String> = folder
            .files
            .iter()
            .chain(with_mod_rs.map(|(name, _)| name))
            .collect();
        for file in files {
            let _ = writeln!(out, "{indent}pub mod {};", rust_ident(file));
        }
        for (name, inner) in &folder.folders {
            if !has_own_file(name, inner) {
                let _ = writeln!(out, "{indent}pub mod {} {{", rust_ident(name));
                write(inner, depth + 1, out);
                let _ = writeln!(out, "{indent}}}");
            }
        }
    }

    let mut root = Folder::default();
    for file in files {
        let path = file.with_extension("");
        let mut names = Vec::new();
        for name in path.iter().map(|name| name.to_string_lossy()) {
            if name != "mod" && rust_ident(&name).unraw() != *name {
                return Err(ModLinesError::InvalidName {
                    file: file.clone(),
                    name: name.into_owned(),
                });
            }
            names.push(name.into_owned());
        }
        let Some(last) = names.pop() else { continue };
        let folder = names.into_iter().fold(&mut root, |folder, name| {
            folder.folders.entry(name).or_default()
        });
        folder.files.insert(last);
    }
    let mut out = String::new();
    write(&root, 0, &mut out);
    Ok(out)
}

/// The same for two texts that declare the same modules in another order or
/// format. `None` if it is not Rust.
fn declarations(text: &str) -> Option<BTreeSet<String>> {
    fn add(items: &[Item], parent: &str, out: &mut BTreeSet<String>) {
        for item in items {
            match item {
                Item::Mod(ItemMod {
                    content: Some((_, items)),
                    ident,
                    ..
                }) => add(items, &format!("{parent}{ident}::"), out),
                item => {
                    out.insert(format!("{parent}{}", quote::quote!(#item)));
                }
            }
        }
    }

    let mut out = BTreeSet::new();
    add(&syn::parse_file(text).ok()?.items, "", &mut out);
    Some(out)
}

fn modules(items: &[Item]) -> impl Iterator<Item = &ItemMod> {
    items.iter().filter_map(|item| match item {
        Item::Mod(module) => Some(module),
        _ => None,
    })
}

/// Follows `mod` lines as Rust does.
struct Listed<'a> {
    source_dir: &'a Path,
    files: HashSet<PathBuf>,
}

impl<'a> Listed<'a> {
    fn new(source_dir: &'a Path) -> Self {
        Self {
            source_dir,
            files: HashSet::new(),
        }
    }

    /// Adds the files that `text` leads to. Its modules are in the folder
    /// `inside`, and the file itself in `folder`. False if some file does not
    /// parse.
    fn add_file_contents(&mut self, text: &str, inside: &Path, folder: &Path) -> bool {
        syn::parse_file(text).is_ok_and(|file| self.add(&file.items, inside, folder))
    }

    fn add(&mut self, items: &[Item], inside: &Path, folder: &Path) -> bool {
        modules(items).all(|module| {
            let name = module.ident.unraw().to_string();
            let path = module
                .attrs
                .iter()
                .find_map(|attribute| path_in(&attribute.meta));
            let own_folder = inside.join(&name);
            if let Some((_, items)) = &module.content {
                let inside = path.map_or(own_folder, |path| inside.join(path));
                return self.add(items, &inside, &inside);
            }
            let mut candidates = Vec::new();
            let by_path = path.clone().into_iter().chain(conditional_paths(module));
            candidates.extend(by_path.map(|path| (without_dots(&folder.join(path)), true)));
            if path.is_none() {
                candidates.push((inside.join(format!("{name}.rs")), false));
                candidates.push((own_folder.join("mod.rs"), false));
            }
            candidates.into_iter().all(|(file, is_by_path)| {
                let Ok(text) = fs::read_to_string(self.source_dir.join(&file)) else {
                    return true;
                };
                let folder = file.parent().unwrap_or(Path::new("")).to_path_buf();
                let inside = if is_by_path { &folder } else { &own_folder };
                // A file can lead back to itself with a `#[path]`.
                !self.files.insert(file) || self.add_file_contents(&text, inside, &folder)
            })
        })
    }
}

/// The `x.rs` of `path = "x.rs"`.
fn path_in(meta: &Meta) -> Option<String> {
    let Meta::NameValue(meta) = meta else {
        return None;
    };
    match &meta.value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(path),
            ..
        }) if meta.path.is_ident("path") => Some(path.value()),
        _ => None,
    }
}

/// The `x.rs` of each `#[cfg_attr(unix, path = "x.rs")]`. Only Cargo knows which
/// of them applies, so all of them count.
fn conditional_paths(module: &ItemMod) -> Vec<String> {
    let mut paths = Vec::new();
    let mut next: Vec<Meta> = module.attrs.iter().map(|it| it.meta.clone()).collect();
    while let Some(meta) = next.pop() {
        let Meta::List(list) = &meta else {
            continue;
        };
        if !list.path.is_ident("cfg_attr") {
            continue;
        }
        let parse = Punctuated::<Meta, Token![,]>::parse_terminated;
        for part in list.parse_args_with(parse).into_iter().flatten().skip(1) {
            paths.extend(path_in(&part));
            next.push(part);
        }
    }
    paths
}

/// Without `.` and, where possible, `..`. Does not look at the disk.
#[must_use]
pub fn without_dots(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with `lib.rs` and some other files.
    fn update(lib_rs: &str, files: &[(&str, &str)]) -> Result<(String, Vec<String>), String> {
        let folder = tempfile::tempdir().unwrap();
        for (path, text) in files.iter().chain(&[("lib.rs", lib_rs)]) {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
        let lines = update_mod_lines(folder.path(), &paths).map_err(|error| error.to_string())?;
        let unlisted = lines.unlisted.iter().map(|path| path.display().to_string());
        Ok((lines.lib_rs, unlisted.collect()))
    }

    #[test]
    fn lists_files_between_the_markers_only() {
        let files = [
            ("password.rs", ""),
            ("oauth/github.rs", ""),
            ("oauth/type.rs", ""),
            ("store.rs", "mod disk;"),
            ("store/disk.rs", ""),
            ("store/forgotten.rs", ""),
            ("tree/mod.rs", ""),
        ];
        let lib_rs = format!("use x::y;\n\n{EMPTY}\nfn  mine( ) {{}}\n");
        let (updated, unlisted) = update(&lib_rs, &files).unwrap();
        assert_eq!(
            updated,
            "use x::y;\n\n\
             // <baml> Written by baml. Edits in here are replaced.\n\
             pub mod password;\n\
             pub mod store;\n\
             pub mod tree;\n\
             pub mod oauth {\n    pub mod github;\n    pub mod r#type;\n}\n\
             // </baml>\n\
             \nfn  mine( ) {}\n"
        );
        assert_eq!(unlisted, ["store/forgotten.rs"]);

        let (removed, _) = update(&updated, &files[..1]).unwrap();
        assert!(
            removed.contains("replaced.\npub mod password;\n// </baml>"),
            "{removed}"
        );
        let (removed, _) = update(&removed, &[]).unwrap();
        assert_eq!(removed, lib_rs);
    }

    #[test]
    fn formatting_is_not_a_difference() {
        let lib_rs = "// <baml>\r\npub mod b;\r\n\r\npub   mod a;\r\n// </baml>\r\n";
        let files = [("a.rs", ""), ("b.rs", ""), ("c.rs", "")];
        assert_eq!(update(lib_rs, &files[..2]).unwrap().0, lib_rs);
        assert_eq!(
            update(lib_rs, &files).unwrap().0,
            "// <baml>\r\npub mod a;\r\npub mod b;\r\npub mod c;\r\n// </baml>\r\n"
        );
    }

    #[test]
    fn modules_that_the_user_declares_stay_theirs() {
        let files = [
            ("a.rs", ""),
            ("b/one.rs", ""),
            ("b/two.rs", ""),
            ("c.rs", ""),
            ("not-a-name.rs", ""),
        ];
        let mine = "mod a;\nmod b {\n    mod one;\n}\n\
                    #[path = \"./not-a-name.rs\"]\nmod d;\n";
        let (same, unlisted) = update(mine, &files).unwrap();
        assert_eq!(same, mine);
        assert_eq!(unlisted, ["b/two.rs", "c.rs"]);

        let (updated, unlisted) = update(&format!("{mine}{EMPTY}"), &files[..4]).unwrap();
        assert!(
            updated.contains("replaced.\npub mod c;\n// </baml>"),
            "{updated}"
        );
        assert_eq!(unlisted, ["b/two.rs"]);
    }

    #[test]
    fn files_that_the_user_includes_by_path_are_not_listed_again() {
        let files = [
            ("helpers.rs", "mod inner;"),
            ("inner.rs", ""),
            ("not-a-name.rs", ""),
            ("oauth/github.rs", ""),
            ("oauth/google.rs", ""),
        ];
        let mine = "#[path = \"helpers.rs\"]\nmod util;\n\
                    #[path = \"not-a-name.rs\"]\nmod custom;\n\
                    #[path = \"oauth/github.rs\"]\nmod github;\n";
        let (updated, unlisted) = update(&format!("{mine}{EMPTY}"), &files).unwrap();
        assert!(
            updated.contains("replaced.\npub mod oauth {\n    pub mod google;\n}\n// </baml>"),
            "{updated}"
        );
        assert!(unlisted.is_empty(), "{unlisted:?}");

        // What an unfinished file leads to is not known.
        let unfinished = format!("mod a;\n{EMPTY}");
        let files = [("a.rs", "#[path = \"b.rs\"] mod c; fn f( {"), ("b.rs", "")];
        assert_eq!(update(&unfinished, &files).unwrap(), (unfinished, vec![]));
    }

    #[test]
    fn only_comments_of_the_file_itself_are_markers() {
        let files = [("a.rs", "")];
        let quoted = "//! Docs, with an é.\n/// More.\nconst A: &str = r#\"\n// <baml>\n\"#;\n\
                      /* /* */\n// </baml>\n*/\nfn f() {\n    // <baml>\n}\n";
        let (same, unlisted) = update(quoted, &files).unwrap();
        assert_eq!(same, quoted);
        assert_eq!(unlisted, ["a.rs"]);

        let (updated, unlisted) = update(&format!("{quoted}{EMPTY}"), &files).unwrap();
        let start = updated.strip_prefix(quoted).unwrap();
        assert!(
            start.ends_with("replaced.\npub mod a;\n// </baml>\n"),
            "{updated}"
        );
        assert!(unlisted.is_empty(), "{unlisted:?}");
    }

    #[test]
    fn files_that_only_some_systems_include() {
        let files = [
            ("mac.rs", ""),
            ("other.rs", ""),
            ("sys.rs", ""),
            ("c.rs", ""),
        ];
        let mine = "#[cfg_attr(target_os = \"macos\", path = \"mac.rs\")]\n\
                    #[cfg_attr(windows, cfg_attr(test, path = \"other.rs\"))]\nmod sys;\n";
        let (updated, _) = update(&format!("{mine}{EMPTY}"), &files).unwrap();
        assert!(
            updated.ends_with("replaced.\npub mod c;\n// </baml>\n"),
            "{updated}"
        );
    }

    #[test]
    fn what_cannot_be_updated() {
        let files = [("a.rs", "")];
        for broken in ["// <baml>\n", "// </baml>\n// <baml>\n"] {
            let error = update(broken, &files).unwrap_err();
            assert!(error.contains("Delete both"), "{error}");
        }
        let error = update(EMPTY, &[("my-words.rs", "")]).unwrap_err();
        assert!(error.contains("`my-words` is not a valid name"), "{error}");
        let unfinished = format!("fn f( {{\n{EMPTY}");
        assert_eq!(update(&unfinished, &files).unwrap(), (unfinished, vec![]));
    }
}
