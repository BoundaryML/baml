use std::{cell::RefCell, collections::HashMap, fmt::Write, path::Path, rc::Rc};

use baml_db::{
    ProjectDatabase, SourceFile,
    baml_compiler_diagnostics::{
        DiagnosticIdentifierKind, DiagnosticMessageHighlightError, DiagnosticMessageHighlighter,
        DiagnosticMessageKind, HighlightAttributes, HighlightColor, HighlightSpan,
    },
};
use baml_ide::{
    DefinitionKind, ModifierSet, SemanticToken, SemanticTokenType, metrics::written_declaration,
    semantic_highlight_style, semantic_tokens,
};
use console::{Color, Style};
use text_size::{TextRange, TextSize};

fn style_for(token_type: SemanticTokenType, modifiers: ModifierSet) -> Style {
    let spec = semantic_highlight_style(token_type, modifiers);
    let mut style = match spec.foreground {
        Some(HighlightColor::Green) => Style::new().green(),
        Some(HighlightColor::Yellow) => Style::new().yellow(),
        Some(HighlightColor::Magenta) => Style::new().magenta(),
        Some(HighlightColor::Cyan) => Style::new().cyan(),
        Some(HighlightColor::BrightYellow) => Style::new().yellow().bright(),
        Some(HighlightColor::BrightBlue) => Style::new().blue().bright(),
        Some(HighlightColor::BrightMagenta) => Style::new().magenta().bright(),
        Some(HighlightColor::BrightCyan) => Style::new().cyan().bright(),
        None => Style::new(),
    };
    if spec.attributes.contains(HighlightAttributes::BOLD) {
        style = style.bold();
    }
    if spec.attributes.contains(HighlightAttributes::DIM) {
        style = style.dim();
    }
    if spec.attributes.contains(HighlightAttributes::ITALIC) {
        style = style.italic();
    }
    if spec.attributes.contains(HighlightAttributes::STRIKETHROUGH) {
        style = style.strikethrough();
    }
    style.force_styling(true)
}

fn style_for_plain(token_type: SemanticTokenType) -> Style {
    style_for(token_type, ModifierSet::empty())
}

fn kind_style(kind: DefinitionKind) -> Style {
    use DefinitionKind as K;
    use SemanticTokenType as T;
    style_for_plain(match kind {
        K::Class => T::Class,
        K::Enum => T::Enum,
        K::Interface => T::Interface,
        K::TypeAlias | K::AssociatedType => T::Type,
        K::Function => T::Function,
        K::Method => T::Method,
        K::Field => T::Property,
        K::Variant => T::EnumMember,
        K::Parameter => T::Parameter,
        K::Let | K::Binding => T::Variable,
    })
}

fn highlight_fqn(name: &str, leaf_kind: DefinitionKind) -> String {
    highlight_fqn_opt(name, Some(leaf_kind))
}

fn highlight_fqn_opt(name: &str, leaf_kind: Option<DefinitionKind>) -> String {
    let namespace = style_for_plain(SemanticTokenType::Namespace);
    let dot = style_for_plain(SemanticTokenType::Operator);
    let leaf = leaf_kind.map_or_else(|| namespace.clone(), kind_style);
    let mut out = String::new();
    let mut parts = name.split('.').peekable();
    while let Some(part) = parts.next() {
        let style = if parts.peek().is_none() {
            &leaf
        } else {
            &namespace
        };
        let _ = write!(out, "{}", style.apply_to(part));
        if parts.peek().is_some() {
            let _ = write!(out, "{}", dot.apply_to('.'));
        }
    }
    out
}

fn highlight_name_padded(name: &str, leaf_kind: DefinitionKind, width: usize) -> String {
    let pad = width.saturating_sub(name.chars().count());
    format!("{}{}", highlight_fqn(name, leaf_kind), " ".repeat(pad))
}

fn highlight_str(text: &str) -> String {
    let toks = classify_fragment(text).unwrap_or_default();
    styled_from_tokens(text, 0, &toks)
}

/// The fragment's tokens, or `None` if it does not parse.
fn classify_fragment(text: &str) -> Option<Vec<SemanticToken>> {
    thread_local! {
        static SCRATCH_DB: RefCell<(ProjectDatabase, baml_db::SourceRoot)> = RefCell::new({
            let mut db = ProjectDatabase::new();
            db.ensure_stdlib_sources();
            let root = db
                .add_source_root(baml_db::SourceRootSpec::new(Path::new("/baml-fragment-scratch").to_path_buf(), baml_db::SourceRootKind::Workspace))
                .unwrap_or_else(|e| unreachable!("scratch workspace root must be addable: {e}"));
            (db, root)
        });
    }
    SCRATCH_DB.with(|db| {
        let (db, root) = &mut *db.borrow_mut();
        let file = db
            .add_or_update_file_in(
                *root,
                Path::new("/baml-fragment-scratch/fragment.baml"),
                text,
            )
            .unwrap_or_else(|e| unreachable!("the fragment is in its root: {e}"));
        if !baml_parser::typed_parse_errors(db, file).is_empty() {
            return None;
        }
        let mut toks = semantic_tokens(db, file).clone();
        toks.sort_by_key(|t| t.range.start());
        Some(toks)
    })
}

type CachedHighlight = Result<Vec<HighlightSpan>, DiagnosticMessageHighlightError>;

#[derive(Default)]
pub struct MessageHighlighter {
    cache: RefCell<HashMap<(DiagnosticMessageKind, String), CachedHighlight>>,
}

impl DiagnosticMessageHighlighter for MessageHighlighter {
    fn highlight(
        &self,
        kind: DiagnosticMessageKind,
        text: &str,
    ) -> Result<Vec<HighlightSpan>, DiagnosticMessageHighlightError> {
        let key = (kind, text.to_string());
        if let Some(cached) = self.cache.borrow().get(&key) {
            return cached.clone();
        }
        let highlights = match kind {
            DiagnosticMessageKind::TypeExpression => {
                let prefix = "type __Diagnostic = ";
                let source = format!("{prefix}{text}");
                fragment_spans(&source, prefix.len(), text.len())
            }
            DiagnosticMessageKind::Code => {
                let prefix = "function __Diagnostic() -> null { ";
                let source = format!("{prefix}{text}; null }}");
                fragment_spans(&source, prefix.len(), text.len())
            }
            DiagnosticMessageKind::Identifier(kind) => {
                let token_type = match kind {
                    DiagnosticIdentifierKind::Type => SemanticTokenType::Type,
                    DiagnosticIdentifierKind::Function => SemanticTokenType::Function,
                    DiagnosticIdentifierKind::Field => SemanticTokenType::Property,
                    DiagnosticIdentifierKind::Variable => SemanticTokenType::Variable,
                    DiagnosticIdentifierKind::EnumVariant => SemanticTokenType::EnumMember,
                    DiagnosticIdentifierKind::Attribute => SemanticTokenType::Decorator,
                };
                Ok((!text.is_empty())
                    .then(|| HighlightSpan {
                        range: TextRange::new(0.into(), fragment_text_size(text.len())),
                        style: semantic_highlight_style(token_type, ModifierSet::empty()),
                    })
                    .into_iter()
                    .collect())
            }
        };
        self.cache.borrow_mut().insert(key, highlights.clone());
        highlights
    }
}

fn fragment_spans(
    source: &str,
    fragment_start: usize,
    fragment_len: usize,
) -> Result<Vec<HighlightSpan>, DiagnosticMessageHighlightError> {
    let fragment_end = fragment_start + fragment_len;
    // Messages also quote tokens, such as `;`, that are not code by themselves.
    let tokens = classify_fragment(source).ok_or(DiagnosticMessageHighlightError)?;
    Ok(tokens
        .into_iter()
        .filter_map(|token| {
            let start: usize = token.range.start().into();
            let end: usize = token.range.end().into();
            let start = start.max(fragment_start);
            let end = end.min(fragment_end);
            (start < end).then(|| HighlightSpan {
                range: TextRange::new(
                    fragment_text_size(start - fragment_start),
                    fragment_text_size(end - fragment_start),
                ),
                style: semantic_highlight_style(token.token_type, token.modifiers),
            })
        })
        .collect())
}

fn fragment_text_size(size: usize) -> TextSize {
    TextSize::from(u32::try_from(size).expect("diagnostic fragment exceeds 4 GiB"))
}

/// Render `slice` (the source text starting at byte offset `slice_start`) with
/// every overlapping token colored; bytes no token claims stay plain. Assumes
/// `tokens` is sorted by start; on overlap the first writer wins.
fn styled_from_tokens(slice: &str, slice_start: usize, tokens: &[SemanticToken]) -> String {
    let end = slice_start + slice.len();
    let mut out = String::new();
    let mut cursor = 0usize;
    for tok in tokens {
        let ts: usize = tok.range.start().into();
        let te: usize = tok.range.end().into();
        if te <= slice_start {
            continue;
        }
        if ts >= end {
            break;
        }
        let s = ts.max(slice_start) - slice_start;
        let e = te.min(end) - slice_start;
        if s < cursor {
            continue;
        }
        out.push_str(&slice[cursor..s]);
        push_styled(
            &mut out,
            &slice[s..e],
            &style_for(tok.token_type, tok.modifiers),
        );
        cursor = e;
    }
    out.push_str(&slice[cursor..]);
    out
}

fn osc8(uri: &str, text: &str) -> String {
    format!("\x1b]8;;{uri}\x1b\\{text}\x1b]8;;\x1b\\")
}

fn file_uri(path: &Path) -> String {
    let mut s = String::from("file://");
    for ch in path.to_string_lossy().chars() {
        match ch {
            ' ' => s.push_str("%20"),
            '%' => s.push_str("%25"),
            '#' => s.push_str("%23"),
            '?' => s.push_str("%3F"),
            _ => s.push(ch),
        }
    }
    s
}

/// A report's `text` is handed the one for stdout; [`Painter::stderr`] is the
/// one for everything else. Call sites never branch on color, and no stream gets
/// codes because its sibling is a terminal.
pub struct Painter {
    color: bool,
    hyperlinks: bool,
}

impl Painter {
    /// Built by the output module only, from each stream's resolved policy.
    pub(crate) fn new(color: bool, hyperlinks: bool) -> Self {
        Self { color, hyperlinks }
    }

    pub fn stderr() -> Self {
        crate::output::stderr_painter()
    }

    fn apply(&self, style: Style, text: impl std::fmt::Display) -> String {
        style.force_styling(self.color).apply_to(text).to_string()
    }

    /// A section header or status verb, in the brand purple.
    pub fn accent(&self, text: impl std::fmt::Display) -> String {
        const PURPLE: Color = Color::TrueColor(0xA8, 0x55, 0xF7);
        self.apply(Style::new().fg(PURPLE).bold(), text)
    }

    pub fn dim(&self, text: impl std::fmt::Display) -> String {
        self.apply(Style::new().dim(), text)
    }

    pub fn good(&self, text: impl std::fmt::Display) -> String {
        self.apply(Style::new().green().bold(), text)
    }

    /// A warning's label.
    pub fn warn(&self, text: impl std::fmt::Display) -> String {
        self.apply(Style::new().yellow().bold(), text)
    }

    /// An error's label, or a state that is off or failing.
    pub fn bad(&self, text: impl std::fmt::Display) -> String {
        self.apply(Style::new().red().bold(), text)
    }

    pub fn url(&self, text: impl std::fmt::Display) -> String {
        self.apply(Style::new().cyan(), text)
    }

    /// Whether this stream renders color. Also gates the verbatim-vs-cleaned body
    /// rendering fork in `describe` (a behavior choice, not just a color toggle).
    pub fn enabled(&self) -> bool {
        self.color
    }

    pub fn fqn(&self, name: &str, leaf_kind: DefinitionKind) -> String {
        self.fqn_opt(name, Some(leaf_kind))
    }

    pub fn fqn_opt(&self, name: &str, leaf_kind: Option<DefinitionKind>) -> String {
        if self.color {
            highlight_fqn_opt(name, leaf_kind)
        } else {
            name.to_string()
        }
    }

    pub fn name_padded(&self, name: &str, leaf_kind: DefinitionKind, width: usize) -> String {
        if self.color {
            highlight_name_padded(name, leaf_kind, width)
        } else {
            format!("{name:<width$}")
        }
    }

    pub fn kind_label(&self, kind: DefinitionKind, width: usize) -> String {
        let label = kind.as_str();
        if self.color {
            kind_style(kind)
                .apply_to(format!("{label:<width$}"))
                .to_string()
        } else {
            format!("{label:<width$}")
        }
    }

    pub fn fragment(&self, text: &str) -> String {
        if self.color {
            highlight_str(text)
        } else {
            text.to_string()
        }
    }

    pub fn keyword(&self, text: &str) -> String {
        if self.color {
            style_for_plain(SemanticTokenType::Keyword)
                .apply_to(text)
                .to_string()
        } else {
            text.to_string()
        }
    }

    pub fn location(&self, abs_path: &Path, display: &str, line_label: &str) -> String {
        let text = format!("{display}:{line_label}");
        if self.hyperlinks && abs_path.is_absolute() {
            osc8(&file_uri(abs_path), &text)
        } else {
            text
        }
    }
}

pub struct Highlighter<'db> {
    db: &'db ProjectDatabase,
    cache: RefCell<HashMap<SourceFile, Rc<[SemanticToken]>>>,
}

impl<'db> Highlighter<'db> {
    pub fn new(db: &'db ProjectDatabase) -> Self {
        Self {
            db,
            cache: RefCell::new(HashMap::new()),
        }
    }

    fn tokens(&self, file: SourceFile) -> Rc<[SemanticToken]> {
        if let Some(cached) = self.cache.borrow().get(&file) {
            return Rc::clone(cached);
        }
        let mut toks = semantic_tokens(self.db, file).clone();
        toks.sort_by_key(|t| t.range.start());
        let rc: Rc<[SemanticToken]> = toks.into();
        self.cache.borrow_mut().insert(file, Rc::clone(&rc));
        rc
    }

    /// The styles of [`SourceFile::written_text`].
    pub fn spans(&self, file: SourceFile) -> Vec<HighlightSpan> {
        self.written_tokens(file)
            .iter()
            .map(|token| HighlightSpan {
                range: token.range,
                style: semantic_highlight_style(token.token_type, token.modifiers),
            })
            .collect()
    }

    /// The tokens of [`SourceFile::written_text`].
    fn written_tokens(&self, file: SourceFile) -> Rc<[SemanticToken]> {
        let tokens = self.tokens(file);
        let Some(expansion) = file.expansion(self.db) else {
            return tokens;
        };
        let mut tokens: Vec<SemanticToken> = tokens
            .iter()
            .filter(|token| !expansion.is_made(token.range.start()))
            .map(|token| SemanticToken {
                range: expansion.written_range(token.range),
                ..token.clone()
            })
            .collect();
        // A macro can move code, and use it twice.
        tokens.sort_by_key(|token| token.range.start());
        tokens.dedup_by(|next, previous| next.range.start() < previous.range.end());
        tokens.into()
    }

    /// [`Self::range`] for a declaration. If a macro changed it, this is what the
    /// user wrote.
    pub fn declaration(&self, file: SourceFile, range: TextRange) -> String {
        match written_declaration(self.db, file, range) {
            Some(written) => styled_from_tokens(
                &file.written_text(self.db)[written.source],
                written.source.start().into(),
                &self.written_tokens(file),
            ),
            None => self.range(file, range),
        }
    }

    /// Highlight the verbatim source slice `file.text()[range]`.
    ///
    /// Styling is re-opened on every line so no SGR run crosses a `'\n'`, which
    /// keeps the result safe to `split('\n')` for line-budgeting by the caller.
    pub fn range(&self, file: SourceFile, range: TextRange) -> String {
        let text = file.text(self.db);
        let start: usize = range.start().into();
        let end: usize = usize::min(range.end().into(), text.len());
        if start >= end {
            return String::new();
        }
        let slice = &text[start..end];
        styled_from_tokens(slice, start, &self.tokens(file))
    }

    pub fn enclosing_line(&self, file: SourceFile, range: TextRange) -> String {
        let text = file.text(self.db);
        let start: usize = usize::min(range.start().into(), text.len());
        let end: usize = usize::min(range.end().into(), text.len());
        let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
        let line_range = TextRange::new(
            TextSize::from(line_start as u32),
            TextSize::from(line_end as u32),
        );
        self.range(file, line_range).trim().to_string()
    }
}

fn push_styled(out: &mut String, seg: &str, style: &Style) {
    for (i, line) in seg.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if !line.is_empty() {
            let _ = write!(out, "{}", style.apply_to(line));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use baml_db::{
        ProjectDatabase,
        baml_compiler_diagnostics::{
            DiagnosticMessageHighlighter, DiagnosticMessageKind, HighlightColor,
        },
    };
    use baml_ide::{ModifierSet, SemanticTokenType};

    use super::{Highlighter, MessageHighlighter, Painter, highlight_str, style_for};

    #[derive(Debug, PartialEq)]
    enum Sgr {
        Attr(u16),
        Palette(u16),
        Rgb,
    }

    fn sgr_effects(out: &str) -> Vec<Sgr> {
        let mut effects = Vec::new();
        for seq in out.split("\u{1b}[").skip(1) {
            let Some(params) = seq.split('m').next() else {
                continue;
            };
            let mut nums = params.split(';').map(|n| n.parse::<u16>().unwrap_or(0));
            while let Some(n) = nums.next() {
                match n {
                    38 | 48 => match nums.next() {
                        Some(5) => {
                            effects.push(Sgr::Palette(nums.next().unwrap_or(0)));
                        }
                        Some(2) => {
                            let _ = (nums.next(), nums.next(), nums.next());
                            effects.push(Sgr::Rgb);
                        }
                        _ => {}
                    },
                    n => effects.push(Sgr::Attr(n)),
                }
            }
        }
        effects
    }

    fn effects_at(out: &str, needle: &str) -> Vec<Sgr> {
        let prefix = &out[..out.find(needle).unwrap_or_else(|| {
            panic!("{needle:?} not found in {out:?}");
        })];
        let mut active = Vec::new();
        for effect in sgr_effects(prefix) {
            if effect == Sgr::Attr(0) {
                active.clear();
            } else {
                active.push(effect);
            }
        }
        active
    }

    const BOLD: Sgr = Sgr::Attr(1);
    const ITALIC: Sgr = Sgr::Attr(3);
    const YELLOW: Sgr = Sgr::Attr(33);

    #[test]
    fn shared_styles_use_brand_accent_and_default_secondary_text() {
        let painter = Painter::new(true, false);
        let accent = painter.accent("accent");
        assert!(accent.contains("\x1b[38;2;168;85;247m"), "{accent:?}");
        assert!(!accent.contains("\x1b[38;5;"), "{accent:?}");

        let secondary = painter.dim("secondary");
        assert!(secondary.contains("\x1b[2m"), "{secondary:?}");
        assert!(!secondary.contains("\x1b[38;"), "{secondary:?}");
    }

    #[test]
    fn variable_keeps_default_foreground() {
        let styled = style_for(SemanticTokenType::Variable, ModifierSet::empty())
            .apply_to("x")
            .to_string();
        assert_eq!(styled, "x", "no escape codes expected, got {styled:?}");
    }

    #[test]
    fn modifiers_overlay_attributes() {
        let decl = style_for(SemanticTokenType::Class, ModifierSet::DECLARATION)
            .apply_to("Foo")
            .to_string();
        assert!(
            effects_at(&decl, "Foo").contains(&BOLD),
            "declaration not bold: {decl:?}"
        );
        let lib = style_for(SemanticTokenType::Type, ModifierSet::DEFAULT_LIBRARY)
            .apply_to("string")
            .to_string();
        assert!(
            effects_at(&lib, "string").contains(&ITALIC),
            "defaultLibrary not italic: {lib:?}"
        );
    }

    #[test]
    fn diagnostic_spans_use_describe_palette() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let workspace = db
            .add_source_root(baml_db::SourceRootSpec::new(
                Path::new("/test").to_path_buf(),
                baml_db::SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("workspace root must be addable: {e}"));
        let file = db
            .add_or_update_file_in(workspace, Path::new("/test/main.baml"), "class Foo {}\n")
            .unwrap();
        let highlighter = Highlighter::new(&db);
        let span = highlighter
            .spans(file)
            .into_iter()
            .find(|span| span.range == text_size::TextRange::new(6.into(), 9.into()))
            .expect("class name has a semantic token");
        assert_eq!(
            span.style.foreground,
            Some(baml_db::baml_compiler_diagnostics::HighlightColor::Yellow)
        );
        assert!(
            span.style
                .attributes
                .contains(baml_db::baml_compiler_diagnostics::HighlightAttributes::BOLD)
        );
    }

    #[test]
    fn rendered_body_uses_no_fixed_colors() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let workspace = db
            .add_source_root(baml_db::SourceRootSpec::new(
                Path::new("/test").to_path_buf(),
                baml_db::SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("workspace root must be addable: {e}"));
        let src = r#"/// Doc.
class Point { x: int }
function make(v: int) -> Point {
  let p = Point { x: v };
  return p
}
"#;
        let file = db
            .add_or_update_file_in(workspace, Path::new("/test/main.baml"), src)
            .unwrap();
        let hl = Highlighter::new(&db);
        let out = hl.range(
            file,
            text_size::TextRange::new(0.into(), (src.len() as u32).into()),
        );
        for effect in sgr_effects(&out) {
            match effect {
                // Palette slots 0-15 are theme-controlled (console renders
                // bright colors as `38;5;8..=15`); 16 and up is the fixed
                // cube, which ignores the terminal scheme.
                Sgr::Palette(idx) => {
                    assert!(idx < 16, "fixed-cube 256-color {idx} in: {out:?}");
                }
                Sgr::Rgb => panic!("truecolor in: {out:?}"),
                Sgr::Attr(n) => {
                    assert!(n != 30 && n != 37, "forced black/white in: {out:?}");
                }
            }
        }
    }

    #[test]
    fn fragment_classifies_via_compiler() {
        let out = highlight_str("class Foo {\n  x: int\n}");
        let at_decl = effects_at(&out, "Foo");
        assert!(
            at_decl.contains(&YELLOW) && at_decl.contains(&BOLD),
            "class decl not bold+yellow ({at_decl:?}) in: {out:?}"
        );
        let at_type = effects_at(&out, "int");
        assert!(
            at_type.contains(&ITALIC),
            "stdlib type not italic ({at_type:?}) in: {out:?}"
        );
    }

    #[test]
    fn fragment_with_unresolved_names_stays_neutral() {
        let out = highlight_str("let x = SomeUnknownClass { field: rcv.member() };");
        assert!(out.contains("SomeUnknownClass"), "text preserved: {out:?}");
        assert!(
            effects_at(&out, "SomeUnknownClass").contains(&YELLOW),
            "constructor position not typed: {out:?}"
        );
        assert!(
            effects_at(&out, "member").is_empty(),
            "member on unresolved receiver styled: {out:?}"
        );
    }

    #[test]
    fn diagnostic_type_fragments_use_describe_highlighting() {
        let highlighter = MessageHighlighter::default();
        let string = highlighter
            .highlight(DiagnosticMessageKind::TypeExpression, "\"not an int\"")
            .expect("valid string type expression");
        let int = highlighter
            .highlight(DiagnosticMessageKind::TypeExpression, "int")
            .expect("valid primitive type expression");

        assert_eq!(string.len(), 1);
        assert_eq!(string[0].style.foreground, Some(HighlightColor::Green));
        assert_eq!(int.len(), 1);
        assert_eq!(int[0].style.foreground, Some(HighlightColor::Yellow));
        assert!(
            int[0]
                .style
                .attributes
                .contains(baml_db::baml_compiler_diagnostics::HighlightAttributes::ITALIC)
        );
    }

    #[test]
    fn diagnostic_code_fragments_use_describe_highlighting() {
        let highlighter = MessageHighlighter::default();
        let string = highlighter
            .highlight(DiagnosticMessageKind::Code, "\"not an int\"")
            .expect("valid code fragment");

        assert_eq!(string.len(), 1);
        assert_eq!(string[0].style.foreground, Some(HighlightColor::Green));
    }

    #[test]
    fn malformed_diagnostic_code_fragments_fall_back_to_plain_text() {
        let highlighter = MessageHighlighter::default();

        let spans = highlighter.highlight(DiagnosticMessageKind::Code, r"\${...}");

        assert!(
            spans.is_err(),
            "a malformed prose fragment must request no-color diagnostic fallback"
        );
    }
}
