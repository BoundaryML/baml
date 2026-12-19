use std::path::PathBuf;

use baml_base::{Name, PackageClaim, SourceRootKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootSpec {
    pub path: PathBuf,
    pub kind: SourceRootKind,
    pub self_name: Option<Name>,
    pub claim: PackageClaim,
    pub dependencies: Vec<(Name, PathBuf)>,
}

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
    UpsertRoot {
        spec: RootSpec,
        files: Vec<(PathBuf, String)>,
    },
    RemoveRoot {
        path: PathBuf,
    },
    SetOverlay {
        path: PathBuf,
        text: String,
        version: Option<i32>,
    },
    SetDisk {
        path: PathBuf,
        text: String,
    },
    RemoveFile {
        path: PathBuf,
    },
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
