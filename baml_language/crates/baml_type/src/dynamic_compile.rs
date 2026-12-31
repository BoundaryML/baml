//! What a running program sends a compiler to compile one package against
//! the packages it holds, and what comes back when the compile fails.
//!
//! The runtime that asks and the compiler that answers share no other crate,
//! so the request is defined here, below both.

use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MountedPackageNode {
    pub id: u64,
    pub name: String,
    pub lang_name: Option<String>,
    pub interface_bytes: Vec<u8>,
    pub edges: Vec<(String, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicCompileRequest {
    pub package_name: String,
    pub files: Vec<(String, String)>,
    pub nodes: Vec<MountedPackageNode>,
    pub direct_mounts: Vec<(String, u64)>,
    /// What the macros of the package did so far.
    pub macros: MacroRuns,
}

/// The programs that run the macros of one package, as far as they have run. The
/// compiler keeps nothing between two requests: it is asked again with one more
/// answer each time, until it needs none.
#[derive(Debug, Clone, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct MacroRuns {
    /// What each [`MacroStep`] returned, by its program and its requests in a row.
    pub answers: Vec<(String, String)>,
}

/// What a running program asks its compiler.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum CompilerRequest {
    Compile(DynamicCompileRequest),
    /// The syntax tree of code that a macro looks into: a question of the
    /// `ast` package, as JSON.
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
    /// The program, a package with the mounts of the one that is compiled.
    pub package: S,
    /// The argument for the entry point of the program.
    pub requests: String,
}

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

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticAnnotation {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: Option<String>,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticRelatedInfo {
    pub file: Option<String>,
    pub start: u32,
    pub end: u32,
    pub message: String,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub file_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct UnitDiagnostic {
    pub code: String,
    pub message: String,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    pub file: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub severity: DiagnosticSeverity,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub annotations: Vec<DiagnosticAnnotation>,
    pub related_info: Vec<DiagnosticRelatedInfo>,
}

impl UnitDiagnostic {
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
