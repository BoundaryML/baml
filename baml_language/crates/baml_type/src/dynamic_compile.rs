//! What a running program sends a compiler to compile one package against
//! the packages it holds, and what comes back when the compile fails.
//!
//! The runtime that asks and the compiler that answers share no other crate,
//! so the request is defined here, below both.

use borsh::{BorshDeserialize, BorshSerialize};

/// One live package of the program that asks.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MountedPackageNode {
    /// Which package this is to the program, such as the address of its
    /// package object. Nothing reads it but to tell two nodes apart.
    pub id: u64,
    /// The name it claims.
    pub name: String,
    /// The manifest name of the language package this is (`"baml"`,
    /// `"reflect"`, ...), or `None` for any other package.
    pub lang_name: Option<String>,
    /// Its `.bmeta`, as stored.
    pub interface_bytes: Vec<u8>,
    /// Its edges: the name, and the `id` of the node it leads to.
    pub edges: Vec<(String, u64)>,
}

/// One package to compile, and the packages it is compiled against.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicCompileRequest {
    /// The name the compiled package claims.
    pub package_name: String,
    /// Its source files: a [`SourcePath`](baml_base::SourcePath), and the text.
    pub files: Vec<(String, String)>,
    /// The language's packages and every package an edge can reach.
    pub nodes: Vec<MountedPackageNode>,
    /// The compiled package's own edges: the name, and the `id` of the node
    /// it leads to.
    pub direct_mounts: Vec<(String, u64)>,
    /// What the macros of the package did so far.
    pub macros: MacroRuns,
}

/// The programs that run the macros of one package, as far as they have run. The
/// compiler keeps nothing between two requests: it is asked again with one more
/// answer each time, until it needs none.
#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MacroRuns {
    /// The [`MacroStep::program`] of each that is loaded.
    pub loaded: Vec<String>,
    /// What each [`MacroStep`] returned, by its program and its requests in a row.
    pub answers: Vec<(String, String)>,
}

/// What a running program asks its compiler.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum CompilerRequest {
    Compile(DynamicCompileRequest),
    /// The syntax tree of code that a macro looks into: a question of the
    /// `baml.ast` namespace, as JSON.
    Tree(String),
}

/// What the compiler answers. `S` is a compiled package.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum CompilerResponse<S> {
    Ok(S),
    Err(Vec<UnitDiagnostic>),
    /// Macros have to run first.
    Macros(MacroStep<S>),
    /// The answer to [`CompilerRequest::Tree`], as JSON.
    Tree(String),
}

/// A program to run before a package can be compiled.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MacroStep<S> {
    /// Which program this is.
    pub program: String,
    /// The program, unless it is loaded. It is a package with the mounts of the one
    /// that is compiled.
    pub package: Option<S>,
    /// The argument for the entry point of the program.
    pub requests: String,
}

/// How severe a [`UnitDiagnostic`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

impl std::fmt::Display for DiagnosticSeverity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        })
    }
}

/// A styled byte range within a diagnostic's headline, an annotation's label
/// or a related location's message.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: String,
}

/// A primary or secondary source annotation of a [`UnitDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticAnnotation {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: Option<String>,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub is_primary: bool,
}

/// A related source location of a [`UnitDiagnostic`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticRelatedInfo {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: String,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub file_path: Option<String>,
}

/// One diagnostic of a compile, as data.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct UnitDiagnostic {
    pub code: String,
    pub message: String,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    /// The file's path within the package.
    pub file: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub severity: DiagnosticSeverity,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub annotations: Vec<DiagnosticAnnotation>,
    pub related_info: Vec<DiagnosticRelatedInfo>,
}

impl UnitDiagnostic {
    /// An error that no source location has.
    #[must_use]
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            title: None,
            phase: None,
            primary_label: None,
            file: None,
            start: None,
            end: None,
            severity: DiagnosticSeverity::Error,
            message_highlights: Vec::new(),
            annotations: Vec::new(),
            related_info: Vec::new(),
        }
    }

    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == DiagnosticSeverity::Error
    }
}
