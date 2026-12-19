use std::path::{Path, PathBuf};

use super::storage::Telemetry;

pub(crate) fn compute(telemetry: &Telemetry) -> String {
    let root = project_root().unwrap_or_else(|| PathBuf::from("unknown"));
    telemetry.one_way_hash(root.as_os_str().as_encoded_bytes())
}

fn project_root() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let mut current: &Path = cwd.as_path();
    loop {
        if current.join(".git").exists() {
            return Some(current.to_path_buf());
        }
        match current.parent() {
            Some(parent) => current = parent,
            None => return Some(cwd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_up_to_find_git_root() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let sub = repo.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();

        let found = walk_up_for_git(&sub);
        assert_eq!(found.as_deref(), Some(repo.as_path()));
    }

    fn walk_up_for_git(start: &Path) -> Option<PathBuf> {
        let mut current = start;
        loop {
            if current.join(".git").exists() {
                return Some(current.to_path_buf());
            }
            current = current.parent()?;
        }
    }
}
