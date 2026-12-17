//! The owner's mutation vocabulary.
//!
//! Every change to the source set is expressed as a batch of these and applied
//! by [`crate::state::GlobalState::apply`] on the owner thread. Notifications,
//! discovery results, and disk reloads all reduce to this enum; there are no
//! "refresh modes".

use std::path::PathBuf;

use baml_base::{ClaimedIdentity, Name, SourceRootKind};

/// A source root to add or replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSpec {
    pub path: PathBuf,
    pub kind: SourceRootKind,
    /// The package's own name (`[package].name`); `None` for an unnamed
    /// project.
    pub self_name: Option<Name>,
    /// What the project's manifest claims the package is.
    pub claim: ClaimedIdentity,
    /// The packages it depends on, as the name it gives each and the path of
    /// its root. They are linked once the whole batch is in, so a batch can
    /// list its roots in any order.
    pub dependencies: Vec<(Name, PathBuf)>,
}

/// What the mutation does and where, without the text it carries: a log is no
/// place for a person's source.
impl std::fmt::Display for SourceMutation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (what, path) = match self {
            Self::UpsertRoot { spec, .. } => ("load package", &spec.path),
            Self::RemoveRoot { path } => ("remove package", path),
            Self::SetOverlay { path, .. } => ("set open text of", path),
            Self::SetDisk { path, .. } => ("set disk text of", path),
            Self::RemoveFile { path } => ("remove file", path),
            Self::CloseDocument { path } => ("close document", path),
        };
        write!(f, "{what} {}", path.display())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceMutation {
    /// Add a root (or replace its file set) with the given on-disk files.
    /// Open-document overlays win over the listed text for their paths.
    UpsertRoot {
        spec: RootSpec,
        files: Vec<(PathBuf, String)>,
    },
    RemoveRoot {
        path: PathBuf,
    },
    /// An editor buffer's text (didOpen/didChange). Authoritative over disk
    /// while the document is open. `version` is `None` for non-editor
    /// writers (playground edits).
    SetOverlay {
        path: PathBuf,
        text: String,
        version: Option<i32>,
    },
    /// Text read from disk (watched-file change, post-close reload).
    /// Ignored while the path has an open overlay.
    SetDisk {
        path: PathBuf,
        text: String,
    },
    /// The file is gone from disk. Ignored while the path has an open
    /// overlay.
    RemoveFile {
        path: PathBuf,
    },
    /// didClose: the overlay is no longer authoritative. The text is left in
    /// place until a following `SetDisk`/`RemoveFile` reconciles it.
    CloseDocument {
        path: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mutation_is_shown_without_its_text() {
        let mutation = SourceMutation::SetOverlay {
            path: PathBuf::from("/ws/main.baml"),
            text: "secret".to_owned(),
            version: None,
        };
        assert_eq!(mutation.to_string(), "set open text of /ws/main.baml");
    }
}
