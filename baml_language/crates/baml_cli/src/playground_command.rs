use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use baml_db::{
    discover_baml_files, project_source_root,
    workspace::{self, NativeFiles},
};
use clap::Args;

use crate::{
    access::{AccessRule, Pass},
    output::{Command, CommandContext, Outcome},
    project_load::{
        Scope, find_project_root_from, not_in_a_project, resolve_search_start,
        resolve_standalone_file, validate_file_project_flags,
    },
};

/// Open the BAML playground in a browser.
///
/// Serves either a discovered BAML project or one standalone source file. By
/// default, the server selects the first available port starting at 4265 and
/// opens a browser unless the session is headless.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Open the nearest project:
    baml playground

  Serve a specific project without opening a browser:
    baml playground --project-dir ./my-project --no-open

  Serve a standalone file on a fixed port:
    baml playground --file script.baml --port 4265")]
pub struct PlaygroundArgs {
    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    /// Standalone single-file source. Loads only this file (no project discovery).
    #[arg(long, value_name = "PATH", help_heading = "Project options")]
    pub file: Option<PathBuf>,

    /// Listen on exactly this port (errors if unavailable).
    /// Default: the first free port from 4265.
    #[arg(long, value_name = "PORT", help_heading = "Server options")]
    pub port: Option<u16>,

    /// Do not open a browser. Opening is also skipped automatically in
    /// headless sessions (SSH, or no display on Linux).
    #[arg(long, help_heading = "Server options")]
    pub no_open: bool,
}

/// Serves until interrupted, so there is no result: the banner is status.
impl Command for PlaygroundArgs {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = ();

    #[expect(clippy::print_stderr, reason = "the banner is status output")]
    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<()>> {
        let playground_dir = resolve_playground_assets()?;

        let roots = workspace_roots(cx.project_dir.as_deref(), self.file.as_deref())?;
        // The server owns no terminal output (in editor mode its stdout is
        // the LSP channel), so the banner is printed from here once the port
        // is bound.
        let banner_roots = roots.clone();
        let options = baml_lsp_server::PlaygroundServerOptions {
            port: self.port,
            open_browser: !self.no_open && !is_headless_session(baml_env::has_var),
            on_listening: Some(Box::new(move |port| {
                if !crate::reporter::quiet() {
                    eprintln!("{}", playground_banner(port, &banner_roots));
                }
            })),
        };
        baml_lsp_server::run_playground_server(roots, playground_dir, options)?;
        Ok(Outcome::ok(()))
    }
}

fn playground_banner(port: u16, roots: &[PathBuf]) -> String {
    let root = roots
        .first()
        .map(|root| root.display().to_string())
        .unwrap_or_else(|| "(no workspace roots)".to_string());
    format!(
        "\n  Playground:  http://localhost:{port}/\n  Project:     {root}\n\n  \
         Remote machine? Forward the port, then open the URL locally:\n    \
         ssh -L {port}:localhost:{port} <user@host>\n\n  Press Ctrl-C to stop.\n"
    )
}

/// A browser can't usefully open here: an SSH session, or a Linux/BSD session
/// with no display server. `webbrowser` would fall back to text-mode browsers
/// (lynx/w3m) that hijack the terminal. macOS/Windows sessions are never
/// display-less in practice, so only the SSH signal applies there.
fn is_headless_session(has_env: impl Fn(&str) -> bool) -> bool {
    if has_env("SSH_CONNECTION") || has_env("SSH_TTY") {
        return true;
    }
    if cfg!(all(unix, not(target_os = "macos"))) {
        return !has_env("DISPLAY") && !has_env("WAYLAND_DISPLAY");
    }
    false
}

/// What the playground opens: one file, one package, or a whole workspace. Its
/// language server finds the packages itself.
fn workspace_roots(from: Option<&Path>, file: Option<&Path>) -> Result<Vec<PathBuf>> {
    validate_file_project_flags(file, from)?;
    if let Some(file) = file {
        return Ok(vec![resolve_standalone_file(file)?]);
    }
    find_project_root_from(from)?;
    // The playground's LSP discovers projects itself. Check the one it will
    // find.
    let location = workspace::locate(&NativeFiles, &resolve_search_start(from)?);
    let Some(root) = location.workspace.or(location.package) else {
        return Err(not_in_a_project(from)?);
    };
    let has_files = Scope::open(Some(&root))?
        .packages
        .iter()
        .any(|package| !discover_baml_files(&project_source_root(&package.root)).is_empty());
    if !has_files {
        anyhow::bail!("no `.baml` files found in {}", root.display());
    }
    Ok(vec![root])
}

fn resolve_playground_assets() -> Result<Option<PathBuf>> {
    if baml_env::has_var("DEV_BAML_PLAYGROUND_PORT") || baml_env::has_var("DEV_BAML_PLAYGROUND_DIR")
    {
        return Ok(None);
    }

    if let Some(dir) = discover_playground_dir()? {
        return Ok(Some(dir));
    }

    anyhow::bail!(
        "could not find packaged playground assets. For local debugging, run \
         `pnpm --filter app-vscode-webview dev -- --host 127.0.0.1 --port 4000` \
         and set `DEV_BAML_PLAYGROUND_PORT=4000`, or set `DEV_BAML_PLAYGROUND_DIR` \
         to a built app-vscode-webview/dist directory."
    );
}

fn discover_playground_dir() -> Result<Option<PathBuf>> {
    let exe = std::env::current_exe().context("could not resolve current executable")?;
    let Some(bin_dir) = exe.parent() else {
        return Ok(None);
    };

    Ok(playground_dir_candidates(bin_dir)
        .into_iter()
        .find(|path| is_playground_dir(path)))
}

fn playground_dir_candidates(bin_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    candidates.push(bin_dir.join("../assets/playground"));
    candidates.push(bin_dir.join("../dist/playground"));

    for ancestor in bin_dir.ancestors() {
        candidates.push(ancestor.join("typescript2/app-vscode-webview/dist"));
        candidates.push(ancestor.join("../typescript2/app-vscode-webview/dist"));
        candidates.push(ancestor.join("typescript2/app-vscode-ext/dist/playground"));
        candidates.push(ancestor.join("../typescript2/app-vscode-ext/dist/playground"));
    }

    candidates
}

fn is_playground_dir(path: &Path) -> bool {
    path.join("index.html").is_file()
        && path.join("assets/index.js").is_file()
        && path.join("assets/index.css").is_file()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn valid_manifest() -> &'static str {
        "[package]\nname = \"test_project\"\n"
    }

    fn env_with(present: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |key| present.contains(&key)
    }

    #[test]
    fn ssh_connection_implies_headless() {
        assert!(is_headless_session(env_with(&[
            "SSH_CONNECTION",
            "DISPLAY"
        ])));
    }

    #[test]
    fn ssh_tty_implies_headless() {
        assert!(is_headless_session(env_with(&["SSH_TTY", "DISPLAY"])));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn display_present_is_not_headless() {
        assert!(!is_headless_session(env_with(&["DISPLAY"])));
        assert!(!is_headless_session(env_with(&["WAYLAND_DISPLAY"])));
        assert!(is_headless_session(env_with(&[])));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_signals_is_not_headless_on_macos() {
        assert!(!is_headless_session(env_with(&[])));
    }

    #[test]
    fn project_mode_errors_without_project_marker() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("loose.baml"),
            "function main() -> int { 1 }",
        )
        .unwrap();

        let err = workspace_roots(Some(tmp.path()), None).unwrap_err();
        assert!(format!("{err}").contains("doesn't look like it belongs to a BAML project"));
    }

    #[test]
    fn project_mode_accepts_baml_src_marker() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let roots = workspace_roots(Some(tmp.path()), None).unwrap();
        assert_eq!(roots, vec![std::fs::canonicalize(tmp.path()).unwrap()]);
    }

    /// In a workspace the playground opens every package.
    #[test]
    fn project_mode_opens_the_whole_workspace() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.workspace.toml"), "").unwrap();
        for name in ["auth", "search"] {
            let package = tmp.path().join("packages").join(name);
            fs::create_dir_all(package.join("baml_src")).unwrap();
            let manifest = format!("[package]\nname = \"{name}\"\n");
            fs::write(package.join("baml.toml"), manifest).unwrap();
            fs::write(package.join("baml_src/main.baml"), "").unwrap();
        }
        let top = fs::canonicalize(tmp.path()).unwrap();
        for from in ["", "packages/auth"] {
            let roots = workspace_roots(Some(&tmp.path().join(from)), None).unwrap();
            assert_eq!(roots, std::slice::from_ref(&top));
        }
    }

    #[test]
    fn project_mode_accepts_manifest_marker() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let roots = workspace_roots(Some(tmp.path()), None).unwrap();
        assert_eq!(roots, vec![std::fs::canonicalize(tmp.path()).unwrap()]);
    }

    #[test]
    fn project_mode_walks_up_from_baml_src() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("baml.toml"), valid_manifest()).unwrap();
        let src = tmp.path().join("baml_src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.baml"), "function main() -> int { 1 }").unwrap();

        let roots = workspace_roots(Some(&src), None).unwrap();
        assert_eq!(roots, vec![std::fs::canonicalize(tmp.path()).unwrap()]);
    }

    #[test]
    fn file_mode_uses_explicit_standalone_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("script.baml");
        fs::write(&file, "function main() -> int { 1 }").unwrap();

        let roots = workspace_roots(None, Some(&file)).unwrap();
        assert_eq!(roots, vec![std::fs::canonicalize(file).unwrap()]);
    }

    #[test]
    fn repo_dev_assets_prefer_webview_dist_over_extension_copy() {
        let root = Path::new("/tmp/baml");
        let candidates = playground_dir_candidates(&root.join("baml_language/target/debug"));
        let webview = root.join("typescript2/app-vscode-webview/dist");
        let extension = root.join("typescript2/app-vscode-ext/dist/playground");

        let webview_pos = candidates
            .iter()
            .position(|path| path == &webview)
            .expect("webview dist candidate");
        let extension_pos = candidates
            .iter()
            .position(|path| path == &extension)
            .expect("extension dist candidate");
        assert!(webview_pos < extension_pos);
    }

    #[test]
    fn installed_toolchain_assets_are_first_candidate() {
        let bin_dir = Path::new("/tmp/baml-home/toolchains/1.2.3/bin");
        let candidates = playground_dir_candidates(bin_dir);

        assert_eq!(
            candidates.first().unwrap(),
            &Path::new("/tmp/baml-home/toolchains/1.2.3/bin").join("../assets/playground")
        );
    }

    #[test]
    fn playground_dir_requires_static_bundle() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("assets")).unwrap();
        fs::write(
            dir.join("index.html"),
            "<script src=\"/assets/index.js\"></script>",
        )
        .unwrap();
        fs::write(dir.join("assets/index.js"), "console.log('ok')").unwrap();

        assert!(!is_playground_dir(dir));

        fs::write(dir.join("assets/index.css"), "body{}").unwrap();
        assert!(is_playground_dir(dir));
    }
}
