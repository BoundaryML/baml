pub mod comments;
pub mod format;
pub mod ir;
mod newline_style;
pub mod oracle;
pub mod package_source;

use baml_db::{ProjectDatabase, SourceRootSpec};
use baml_parser::ParseError;
use baml_syntax::{
    complete::{CompleteTree, Incomplete},
    nodes::FileTree,
    token::TokenKind,
};
use bumpalo::Bump;
use newline_style::apply_newline_style;

use crate::{comments::Comments, format::Formatter, ir::Docs};

pub fn format(source: &str, options: &FormatOptions) -> Result<String, FormatterError> {
    let (db, source_file) = single_file_db("file.baml", source);
    Ok(format_salsa(&db, source_file, *options)?.apply_to(source))
}

pub(crate) fn single_file_db(name: &str, source: &str) -> (ProjectDatabase, baml_db::SourceFile) {
    let mut db = ProjectDatabase::new();
    let root = db
        .add_source_root(SourceRootSpec::new(
            "<fmt>",
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
    let file = db
        .add_or_update_file_in(root, std::path::Path::new(name), source)
        .unwrap_or_else(|e| unreachable!("the formatter names its one file: {e}"));
    (db, file)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted {
    output: Option<String>,
}

impl Formatted {
    pub fn apply_to(self, raw: &str) -> String {
        match self.output {
            None => raw.to_owned(),
            Some(output) => apply_newline_style(output, raw),
        }
    }
}

#[salsa::tracked(returns(clone))]
pub fn format_salsa(
    db: &dyn salsa::Database,
    file: baml_db::SourceFile,
    options: FormatOptions,
) -> Result<Formatted, FormatterError> {
    let tree = baml_parser::typed_tree(db, file);

    if has_ignore_directive(&tree) {
        return Ok(Formatted { output: None });
    }

    let errors = baml_parser::typed_parse_errors(db, file);
    if !errors.is_empty() {
        return Err(FormatterError::ParseErrors(errors.to_vec()));
    }

    let complete = CompleteTree::try_from(&*tree).map_err(FormatterError::Incomplete)?;
    let index = baml_parser::tree_index(db, file);
    let comments = Comments::from_tree(&tree, &index);
    let bump = Bump::new();
    let formatter = Formatter::new(Docs::new(&bump), &complete, &index, &comments, options);
    let output = formatter.file().print(options);
    oracle::check(&tree, &output).map_err(FormatterError::Violation)?;
    Ok(Formatted {
        output: Some(output),
    })
}

fn has_ignore_directive(tree: &FileTree) -> bool {
    let tokens = tree.tokens();
    tokens.iter().any(|idx| {
        matches!(
            tokens.kind(idx),
            TokenKind::LineComment | TokenKind::BlockComment | TokenKind::UnclosedBlockComment
        ) && comment_contains_ignore_directive(tree.token_text(idx))
    })
}

fn comment_contains_ignore_directive(comment: &str) -> bool {
    const PREFIX: &str = "baml-format";
    let lowercase = comment.to_ascii_lowercase();
    lowercase.match_indices(PREFIX).any(|(start, _)| {
        lowercase[start + PREFIX.len()..]
            .trim_start()
            .strip_prefix(':')
            .is_some_and(|rest| rest.trim_start().starts_with("ignore"))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FormatOptions {
    pub line_width: usize,
    pub indent_width: usize,
}
impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            line_width: 100,
            indent_width: CANONICAL_INDENT_WIDTH,
        }
    }
}

pub const CANONICAL_INDENT_WIDTH: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FormatterError {
    #[error("{0:?}")]
    ParseErrors(Vec<ParseError>),
    #[error("the parse reported no errors but {} is incomplete", .0.node.kind().name())]
    Incomplete(Incomplete),
    #[error("the formatter broke its oracle: {0}")]
    Violation(oracle::Violation),
}

#[cfg(test)]
mod format_options_tests {
    use super::*;

    #[test]
    fn bigint_literal_unions_preserve_the_suffix() {
        let source = "function value() -> 9007199254740993n | \"unsure\" { 9007199254740993n }\n";
        let options = FormatOptions::default();
        let formatted = format(source, &options).expect("bigint literal union should format");
        assert!(formatted.contains("-> 9007199254740993n | \"unsure\""));
        assert_eq!(format(&formatted, &options).unwrap(), formatted);
    }

    #[test]
    fn default_options_use_the_canonical_four_space_indent() {
        let options = FormatOptions::default();
        assert_eq!(CANONICAL_INDENT_WIDTH, 4);
        assert_eq!(options.indent_width, CANONICAL_INDENT_WIDTH);
        let formatted = format("function f() -> int {\n  result\n}\n", &options).unwrap();
        assert_eq!(formatted, "function f() -> int {\n    result\n}\n");
    }

    #[test]
    fn a_long_operator_chain_formats() {
        let terms = vec!["a"; 20_000].join(" + ");
        let source = format!("function f() -> int {{\n    {terms}\n}}\n");
        let options = FormatOptions::default();
        let formatted = format(&source, &options).expect("the chain formats");
        assert_eq!(formatted.lines().count(), 20_000 + 2);
        assert_eq!(format(&formatted, &options).unwrap(), formatted);
    }

    #[test]
    fn items_are_one_blank_line_apart() {
        let source = "class A {}\n\n\nclass B {}\nclass C {}\n";
        let formatted = format(source, &FormatOptions::default()).expect("the file formats");
        assert_eq!(formatted, "class A {}\n\nclass B {}\n\nclass C {}\n");
    }
}

#[cfg(test)]
mod ignore_directive_tests {
    use super::*;

    #[test]
    fn line_comment_directive_preserves_invalid_source_verbatim() {
        let source = "// BAML-FORMAT : ignore\nfunction unfinished(\n";
        let formatted = format(source, &FormatOptions::default())
            .expect("the ignore directive should bypass parse errors");
        assert_eq!(formatted, source);
    }

    #[test]
    fn doc_comment_is_not_an_ignore_directive() {
        let source = "/// baml-format: ignore\nfunction f() -> int { 1 }\n\n\nclass A {}\n";
        let formatted =
            format(source, &FormatOptions::default()).expect("a documented function formats");
        assert_eq!(
            formatted,
            "/// baml-format: ignore\nfunction f() -> int {\n    1\n}\n\nclass A {}\n"
        );
    }

    #[test]
    fn directive_text_inside_a_string_does_not_disable_formatting() {
        let source = "function main() -> string {\n  let marker = \"// baml-format: ignore\";\n  marker\n}\n\n\nclass A {}\n";
        let formatted = format(source, &FormatOptions::default())
            .expect("directive-like string content is ordinary source text");
        assert_ne!(formatted, source);
        assert!(formatted.ends_with("}\n\nclass A {}\n"));
    }
}

#[cfg(test)]
mod rejection_tests {
    use super::*;

    #[test]
    fn expression_bodied_lambda_is_rejected() {
        let options = FormatOptions::default();
        for arrow in ["->", "=>"] {
            let source = format!(
                "function apply() -> int {{\n    let add_one = (x: int) {arrow} x + 1\n    add_one(41)\n}}\n"
            );
            assert!(
                format(&source, &options).is_err(),
                "formatter must reject a lambda body without braces for {arrow}"
            );
        }
    }

    #[test]
    fn function_titles_are_kept() {
        let source = "//# generated text\nfunction generate() -> string {\n    client: \"openai/gpt-4o\"\n    prompt: `hello`\n}\n";
        let formatted =
            format(source, &FormatOptions::default()).expect("a titled function formats");
        assert_eq!(formatted, source);
    }

    #[test]
    fn header_comments_in_declarations_are_rejected() {
        for source in [
            "interface Animal {\n    //# methods\n    function name(self) -> string\n}\n",
            "//# generated text\nclass Generated {\n    text: string,\n}\n",
        ] {
            let error = format(source, &FormatOptions::default())
                .expect_err("formatter should reject headers outside blocks");
            assert!(
                matches!(&error, FormatterError::ParseErrors(errors)
                    if errors.iter().any(|error| error.to_string().contains("`//#` header"))),
                "{error:?}"
            );
        }
    }

    #[test]
    fn removed_type_binding_syntax_does_not_format() {
        for source in [
            "function f(t: reflect.Type) -> int {\n    type T = unreflect(t)\n    1\n}\n",
            "function f() -> int {\n    type T = int[]\n    1\n}\n",
            "function f(t: reflect.Type) -> int {\n    g<unreflect(t)>()\n}\n",
        ] {
            assert!(
                matches!(
                    format(source, &FormatOptions::default()),
                    Err(FormatterError::ParseErrors(_))
                ),
                "expected a parse error for:\n{source}"
            );
        }
    }
}
