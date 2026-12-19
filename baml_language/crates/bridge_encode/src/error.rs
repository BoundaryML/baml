use std::fmt;

use bridge_ctypes::Bounded;

use crate::host::{Head, SlotTy};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Argument(String),
    Result,
    Field(Bounded),
    Index(usize),
    Key(Bounded),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    Argument(String),
    Result,
}

impl From<Root> for PathSegment {
    fn from(root: Root) -> Self {
        match root {
            Root::Argument(name) => PathSegment::Argument(name),
            Root::Result => PathSegment::Result,
        }
    }
}

#[derive(Debug)]
pub enum Error<E> {
    Host(E),
    Value(EncodeError),
    Commit(E),
}

impl<E> From<EncodeError> for Error<E> {
    fn from(error: EncodeError) -> Self {
        Error::Value(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}: {kind}", render_path(path))]
pub struct EncodeError {
    pub path: Vec<PathSegment>,
    pub kind: Box<EncodeErrorKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EncodeErrorKind {
    #[error(transparent)]
    Unfit(UnfitKind<Bounded>),
    #[error(transparent)]
    Fault(FaultKind),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnfitKind<F> {
    #[error("expected {expected}, found {found}")]
    Mismatch { expected: SlotTy, found: F },
    #[error("expected one of {}, found {found}", render_members(members))]
    NoMember { members: Vec<SlotTy>, found: F },
    #[error(
        "{found} fits more than one of {} and the host cannot yet say which member is meant",
        render_members(members)
    )]
    Ambiguous { members: Vec<SlotTy>, found: F },
    #[error("{found} does not fit the literal type {expected}")]
    LiteralMismatch { expected: SlotTy, found: F },
    #[error("map keys must be {expected}, found {found}")]
    MapKey { expected: SlotTy, found: F },
    #[error("cannot encode {found}: it has no BAML type")]
    NoBamlType { found: F },
    #[error(
        "cannot encode {found} as a value of a runtime declaration; pass a value of one as it \
         was received"
    )]
    RuntimeDeclaration { found: F },
    #[error(
        "cannot encode {found}: a callable has no type of its own; declare the slot as a \
         function type"
    )]
    UntypedCallable { found: F },
    #[error("class {class} has no field `{field}`")]
    UnknownField { class: Head, field: Bounded },
    #[error("{class} is built only by BAML; pass the instance you received")]
    ByReference { class: Head },
    #[error("class {class} requires field `{field}`")]
    MissingField { class: Head, field: String },
    #[error("enum {enumeration} has no variant `{variant}`")]
    UnknownVariant { enumeration: Head, variant: Bounded },
    #[error("the fields of this {0} do not determine its type arguments; give them explicitly")]
    MissingTypeArgs(Head),
    #[error("the fields of this {class} disagree about its type argument `{param}`")]
    TypeArgConflict { class: Head, param: String },
    #[error(
        "BAML could not infer a type for `{var}` from the value; pass the call's type arguments"
    )]
    UnboundTypeArgs { var: String },
}

impl<F> UnfitKind<F> {
    pub(crate) fn map_found<G>(self, f: impl FnOnce(F) -> G) -> UnfitKind<G> {
        match self {
            UnfitKind::Mismatch { expected, found } => UnfitKind::Mismatch {
                expected,
                found: f(found),
            },
            UnfitKind::NoMember { members, found } => UnfitKind::NoMember {
                members,
                found: f(found),
            },
            UnfitKind::Ambiguous { members, found } => UnfitKind::Ambiguous {
                members,
                found: f(found),
            },
            UnfitKind::LiteralMismatch { expected, found } => UnfitKind::LiteralMismatch {
                expected,
                found: f(found),
            },
            UnfitKind::MapKey { expected, found } => UnfitKind::MapKey {
                expected,
                found: f(found),
            },
            UnfitKind::NoBamlType { found } => UnfitKind::NoBamlType { found: f(found) },
            UnfitKind::RuntimeDeclaration { found } => {
                UnfitKind::RuntimeDeclaration { found: f(found) }
            }
            UnfitKind::UntypedCallable { found } => UnfitKind::UntypedCallable { found: f(found) },
            UnfitKind::UnknownField { class, field } => UnfitKind::UnknownField { class, field },
            UnfitKind::ByReference { class } => UnfitKind::ByReference { class },
            UnfitKind::MissingField { class, field } => UnfitKind::MissingField { class, field },
            UnfitKind::UnknownVariant {
                enumeration,
                variant,
            } => UnfitKind::UnknownVariant {
                enumeration,
                variant,
            },
            UnfitKind::MissingTypeArgs(class) => UnfitKind::MissingTypeArgs(class),
            UnfitKind::TypeArgConflict { class, param } => {
                UnfitKind::TypeArgConflict { class, param }
            }
            UnfitKind::UnboundTypeArgs { var } => UnfitKind::UnboundTypeArgs { var },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FaultKind {
    #[error("the program declares no class {0}")]
    UnknownClass(Head),
    #[error("the program declares no enum {0}")]
    UnknownEnum(Head),
    #[error("{class} declares {declared} type parameters, the slot states {stated}")]
    ClassArity {
        class: Head,
        declared: usize,
        stated: usize,
    },
    #[error("the value is nested too deeply for the boundary, which carries {limit} wire messages")]
    TooDeep { limit: usize },
    #[error("the value has more than {budget} nodes, more than one call carries")]
    TooLarge { budget: usize },
    #[error("planning the value took more than {budget} steps")]
    TooMuchPlanning { budget: usize },
    #[error("the walker left the type `{ty}` undecided")]
    Undecided { ty: Bounded },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FactsError {
    #[error("the program declares no type alias {0}")]
    UnknownAlias(Head),
    #[error("type alias {0} expands to itself")]
    AliasCycle(Head),
}

fn render_path(path: &[PathSegment]) -> String {
    let mut out = String::new();
    for segment in path {
        match segment {
            PathSegment::Argument(name) => {
                out.push_str("argument `");
                out.push_str(name);
                out.push('`');
            }
            PathSegment::Result => out.push_str("result"),
            PathSegment::Field(name) => {
                out.push('.');
                out.push_str(name.as_str());
            }
            PathSegment::Index(index) => {
                out.push('[');
                out.push_str(&index.to_string());
                out.push(']');
            }
            PathSegment::Key(key) => {
                out.push_str("[key ");
                out.push_str(key.as_str());
                out.push(']');
            }
        }
    }
    if out.is_empty() {
        out.push_str("value");
    }
    out
}

fn render_members(members: &[SlotTy]) -> String {
    struct Members<'a>(&'a [SlotTy]);
    impl fmt::Display for Members<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            for (index, member) in self.0.iter().enumerate() {
                if index > 0 {
                    f.write_str(" | ")?;
                }
                write!(f, "{member}")?;
            }
            Ok(())
        }
    }
    Members(members).to_string()
}
