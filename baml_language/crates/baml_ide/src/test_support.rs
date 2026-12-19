use std::path::{Path, PathBuf};

use baml_base::{SourceFile, SourceRoot};
use baml_db::ProjectDatabase;
pub(crate) use baml_db::testing::TestDbExt;
use text_size::TextSize;

pub(crate) fn export_blob(package: &str, source: &str) -> Vec<u8> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/ide-export"));
    let root = db.dependency(package);
    db.file(Path::new(&format!("<builtin>/{package}/lib.baml")), source);
    baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &baml_compiler2_hir_ty::package_interface::export_interface(&db, root),
    )
    .unwrap_or_else(|e| unreachable!("a package interface serializes: {e}"))
}

pub(crate) const CURSOR_MARKER: &str = "<[CURSOR]";

pub(crate) struct CursorTest {
    pub(crate) db: ProjectDatabase,
    pub(crate) cursor: Cursor,
}

pub(crate) struct Cursor {
    pub(crate) file: SourceFile,
    pub(crate) offset: TextSize,
}

impl CursorTest {
    pub(crate) fn new(source: &str) -> Self {
        Self::with_filename("test.baml", source)
    }

    pub(crate) fn with_filename(filename: &str, source: &str) -> Self {
        let mut builder = CursorTestBuilder::default();
        builder.source(filename, source);
        builder.build()
    }

    pub(crate) fn builder() -> CursorTestBuilder {
        CursorTestBuilder::default()
    }

    pub(crate) fn format_file_range(
        &self,
        file: SourceFile,
        range: text_size::TextRange,
    ) -> String {
        let filename = file.path(&self.db).file_name().to_string();

        let text = file.text(&self.db);
        let offset: usize = range.start().into();
        let (line, col) = offset_to_line_col(text, offset);

        format!("{filename}:{line}:{col}")
    }

    pub(crate) fn format_file_range_with_text(
        &self,
        file: SourceFile,
        range: text_size::TextRange,
    ) -> String {
        let base = self.format_file_range(file, range);
        let text = file.text(&self.db);
        let start: usize = range.start().into();
        let end: usize = range.end().into();
        format!("{base} -> {}", &text[start..end])
    }
}

#[derive(Default)]
pub(crate) struct CursorTestBuilder {
    sources: Vec<FixtureSource>,
}

struct FixtureSource {
    filename: String,
    content: String,
    cursor_offset: Option<TextSize>,
}

impl CursorTestBuilder {
    pub(crate) fn source(&mut self, filename: &str, content: &str) -> &mut Self {
        let (clean_content, cursor_offset) = extract_cursor_marker(content);

        self.sources.push(FixtureSource {
            filename: filename.to_string(),
            content: clean_content,
            cursor_offset,
        });

        self
    }

    pub(crate) fn build(self) -> CursorTest {
        let cursor_files: Vec<_> = self
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| s.cursor_offset.is_some())
            .collect();

        assert!(
            cursor_files.len() == 1,
            "Expected exactly one {CURSOR_MARKER} marker, found {} across {} files",
            cursor_files.len(),
            self.sources.len()
        );

        let (cursor_file_idx, _) = cursor_files[0];

        let mut db = ProjectDatabase::default();
        db.workspace(Path::new("/test"));

        let mut source_file_handles: Vec<SourceFile> = Vec::new();
        for source in &self.sources {
            let path = PathBuf::from("/test").join(&source.filename);
            source_file_handles.push(db.file(&path, &source.content));
        }

        let cursor_offset = self.sources[cursor_file_idx]
            .cursor_offset
            .unwrap_or_else(|| unreachable!("cursor_files filtered on Some"));
        let cursor_file = source_file_handles[cursor_file_idx];

        CursorTest {
            db,
            cursor: Cursor {
                file: cursor_file,
                offset: cursor_offset,
            },
        }
    }
}

fn extract_cursor_marker(source: &str) -> (String, Option<TextSize>) {
    if let Some(marker_pos) = source.find(CURSOR_MARKER) {
        let cursor_offset = TextSize::try_from(marker_pos)
            .unwrap_or_else(|_| unreachable!("fixture sources are far below 4 GiB"));

        let mut clean = String::with_capacity(source.len() - CURSOR_MARKER.len());
        clean.push_str(&source[..marker_pos]);
        clean.push_str(&source[marker_pos + CURSOR_MARKER.len()..]);

        (clean, Some(cursor_offset))
    } else {
        (source.to_string(), None)
    }
}

pub(crate) fn offset_to_line_col(content: &str, offset: usize) -> (usize, usize) {
    let clamped = offset.min(content.len());
    let before = &content[..clamped];
    let line = before.matches('\n').count() + 1;
    let last_newline = before.rfind('\n').map(|p| p + 1).unwrap_or(0);
    let column = clamped - last_newline + 1;
    (line, column)
}

pub(crate) struct ProjectTest {
    pub(crate) db: ProjectDatabase,
    pub(crate) package: SourceRoot,
    pub(crate) files: Vec<SourceFile>,
}

impl ProjectTest {
    pub(crate) fn builder() -> ProjectTestBuilder {
        ProjectTestBuilder::default()
    }
}

#[derive(Default)]
pub(crate) struct ProjectTestBuilder {
    sources: Vec<(String, String)>,
}

impl ProjectTestBuilder {
    pub(crate) fn source(&mut self, filename: &str, content: &str) -> &mut Self {
        self.sources
            .push((filename.to_string(), content.to_string()));
        self
    }

    pub(crate) fn build(self) -> ProjectTest {
        let mut db = ProjectDatabase::default();
        let package = db.workspace(Path::new("/test"));

        let mut files: Vec<SourceFile> = Vec::new();
        for (filename, content) in &self.sources {
            let path = PathBuf::from("/test").join(filename);
            files.push(db.file(&path, content));
        }

        ProjectTest { db, package, files }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_cursor_marker_removes_marker_and_records_offset() {
        let source = "class Foo<[CURSOR] {}";
        let (clean, offset) = extract_cursor_marker(source);

        assert_eq!(clean, "class Foo {}");
        assert_eq!(offset, Some(TextSize::from(9)));
    }

    #[test]
    fn extract_cursor_marker_without_marker_is_identity() {
        let source = "class Foo {}";
        let (clean, offset) = extract_cursor_marker(source);

        assert_eq!(clean, "class Foo {}");
        assert_eq!(offset, None);
    }
}
