//! The check of what the bindings depend on, started before the bindings
//! are written.
//!
//! A port ends with a check of its Rust, which first compiles every crate the
//! bindings depend on and runs every build script. Those crates are the copies
//! of the sources, which are there long before the bindings. So a port whose
//! bindings were never built checks, as soon as the copies are made, a project
//! that stands in for it: one with a single `rust function` and the same
//! dependencies, built in the same directory. Cargo tells a crate by how it is
//! compiled and where it is from the workspace's root, and the copies are in
//! the same place from both. So the check of the bindings finds the crates this
//! one compiled, and compiles again only those whose sources the port wrote
//! since.

use std::path::Path;
use std::process::{Child, Stdio};

use anyhow::{Context as _, Result, ensure};

use crate::checks;
use crate::fill;
use crate::patch::{self, Sources};

/// A BAML project that has Rust: its manifest, and its source.
const MANIFEST: &str = "[package]\nname = \"port_ahead\"\n";
const STAND_IN: &str = "rust function stand_in() -> int\n";

/// A check that runs ahead of the one of the bindings.
pub(crate) struct Ahead {
    check: Child,
    /// The project it checks, which is gone with it.
    _project: tempfile::TempDir,
}

impl Ahead {
    /// Starts the check for the port in `out`, whose bindings depend on the
    /// crates of `sources`, unless there is something of an earlier build of
    /// the bindings: then Cargo compiles only what changed, and this check
    /// would compile the copies as they are before the port has written to
    /// them what it did the last time.
    pub(crate) fn start(out: &Path, baml_cli: &Path, sources: &Sources) -> Result<Option<Ahead>> {
        let out = out
            .canonicalize()
            .with_context(|| format!("finding {}", out.display()))?;
        let target = out.join(checks::TARGET);
        if target.exists() {
            return Ok(None);
        }
        let stand_in = tempfile::tempdir().context("creating a scratch directory")?;
        let project = stand_in.path();
        std::fs::write(project.join("baml.toml"), MANIFEST)?;
        std::fs::create_dir(project.join("baml_src"))?;
        std::fs::write(project.join("baml_src/root.baml"), STAND_IN)?;
        checks::add_skill(baml_cli, project)?;
        let errors = checks::check(baml_cli, project)?;
        ensure!(errors.is_empty(), "BAML rejects `{STAND_IN}`");
        let crates: Vec<_> = sources.crates.values().cloned().collect();
        let lock = sources.lock.as_ref().map(|lock| out.join(lock));
        fill::depend(project, &crates, lock.as_deref())?;
        link(&out.join(patch::DIR), &project.join(patch::DIR))?;
        // baml has Cargo build in the project it checks.
        std::fs::create_dir_all(&target)?;
        link(&target, &project.join(checks::TARGET))?;
        let check = checks::baml_check(baml_cli, project)
            .arg("--rust")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("running baml check")?;
        Ok(Some(Ahead {
            check,
            _project: stand_in,
        }))
    }

    /// Waits for the check to end. Whether it went well is for the check of
    /// the bindings to tell.
    pub(crate) fn finish(mut self) -> Result<()> {
        self.check.wait().context("waiting for baml check")?;
        Ok(())
    }
}

impl Drop for Ahead {
    /// A port that fails does not wait for the check.
    fn drop(&mut self) {
        // It may have ended, and then there is nothing to stop.
        let _ = self.check.kill();
        let _ = self.check.wait();
    }
}

/// Makes `at` another name of the directory `dir`.
fn link(dir: &Path, at: &Path) -> Result<()> {
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(dir, at);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(dir, at);
    linked.with_context(|| format!("linking {} to {}", at.display(), dir.display()))
}
