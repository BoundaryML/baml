//! The check of what the bindings depend on, started before the bindings
//! are written.
//!
//! A port ends with a `cargo check` of its bindings, which first compiles
//! every crate they depend on and runs every build script. Those crates are
//! the copies of the sources, which are there long before the bindings. So a
//! port whose bindings were never built checks, as soon as the copies are
//! made, a workspace that stands in for the one of the bindings: the same
//! scaffold, of a BAML project that has one `rust function`, with the same
//! dependencies, built in the same directory. Cargo tells a crate that is
//! not of the workspace by where it is and how it is compiled, so the check
//! of the bindings finds the crates this one compiled, and compiles again
//! only those whose sources the port wrote since. A crate of the workspace
//! it tells by its name and where in the workspace it is, so the project
//! that stands in has a name of its own: its crates are then none of the
//! bindings'.

use std::path::Path;
use std::process::{Child, Stdio};

use anyhow::{Context as _, Result, bail};

use crate::checks;
use crate::fill;
use crate::patch::Sources;

/// A BAML project whose scaffold has a binding crate: its manifest, and
/// its source.
const MANIFEST: &str = "[package]\nname = \"port_ahead\"\n";
const STAND_IN: &str = "rust function stand_in() -> int\n";

/// A check that runs ahead of the one of the bindings.
pub(crate) struct Ahead {
    check: Child,
    /// The workspace it checks, which is gone with it.
    _workspace: tempfile::TempDir,
}

impl Ahead {
    /// Starts the check for the port in `out`, whose bindings depend on the
    /// crates of `sources`, unless there is something of an earlier build of
    /// the bindings: then Cargo compiles only what changed, and this check
    /// would compile the copies as they are before the port has written to
    /// them what it did the last time.
    pub(crate) fn start(out: &Path, baml_cli: &Path, sources: &Sources) -> Result<Option<Ahead>> {
        // Cargo names a package by its path without the links in it.
        let out = out
            .canonicalize()
            .with_context(|| format!("finding {}", out.display()))?;
        let target = out.join("baml_native").join(checks::TARGET);
        if target.exists() {
            return Ok(None);
        }
        let workspace = tempfile::tempdir().context("creating a scratch directory")?;
        let project = workspace.path();
        std::fs::write(project.join("baml.toml"), MANIFEST)?;
        std::fs::create_dir(project.join("baml_src"))?;
        std::fs::write(project.join("baml_src/root.baml"), STAND_IN)?;
        if let Err(text) = fill::scaffold(project, baml_cli)? {
            bail!("`baml-cli pack --native --codegen-only` failed on `{STAND_IN}`:\n{text}");
        }
        let native = project.join("baml_native");
        let crates: Vec<_> = sources.crates.values().cloned().collect();
        let lock = sources.lock.as_ref().map(|lock| out.join(lock));
        fill::depend(&native, &out, &crates, lock.as_deref())?;
        let check = checks::cargo_check(&native, &target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("running cargo check")?;
        Ok(Some(Ahead {
            check,
            _workspace: workspace,
        }))
    }

    /// Waits for the check to end. Whether it went well is for the check of
    /// the bindings to tell.
    pub(crate) fn finish(mut self) -> Result<()> {
        self.check.wait().context("waiting for cargo check")?;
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
