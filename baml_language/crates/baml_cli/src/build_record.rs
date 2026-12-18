//! The record of one build (BEP-088): which commit the package was built
//! from, the hash of its formatted source, the package it produced and the
//! program it linked.
//!
//! Reading git and formatting every source file are not free, so a build
//! that runs its program is described by a provider the engine calls only
//! when a recording starts.

use std::{
    path::Path,
    process::{Command, Stdio},
};

use baml_db::{ProjectDatabase, SourceRoot};
use bex_project::build::{BuildFacts, new_build_id, program_record, registration, unix_now_ns};
use btel_types::{BuildOrigin, BuildRegistration, GitHash, GitInfo};

/// How to describe this build of `package`, whose compiled form is
/// `program`'s root. `None` when the root records no unit hash, which leaves
/// a build of it nothing to name.
fn describe(
    db: &ProjectDatabase,
    package: SourceRoot,
    program: &bex_vm_types::Program,
    origin: BuildOrigin,
    build_id: [u8; 16],
) -> Option<impl FnOnce() -> Option<BuildRegistration> + Send + use<>> {
    let metadata = program
        .packages
        .get(program.root as usize)?
        .metadata
        .clone()?;
    let linked = program_record(program);
    let timestamp_unix_ns = unix_now_ns();
    let db = db.clone();
    Some(move || {
        let facts = BuildFacts {
            build_id,
            timestamp_unix_ns,
            origin,
            git: git_info(package.path(&db)),
            program: linked,
        };
        match registration(&db, package, &metadata, facts) {
            Ok(registration) => Some(registration),
            Err(error) => {
                crate::reporter::print_warning(format_args!(
                    "this build is not recorded in telemetry: {error}"
                ));
                None
            }
        }
    })
}

/// A provider of the record of this build of `package`, for the engine that
/// runs `program`. The program names no build of its own: the engine takes
/// this one.
pub(crate) fn provider(
    db: &ProjectDatabase,
    package: SourceRoot,
    program: &mut bex_vm_types::Program,
    origin: BuildOrigin,
) -> Option<bex_engine::BuildProvider> {
    program.set_build(None);
    Some(Box::new(describe(
        db,
        package,
        program,
        origin,
        new_build_id(),
    )?))
}

/// Where the artifact built under `policy` from the project at
/// `project_root` registers its build: where the artifact's own recordings
/// go when it embeds a credential, so its spans find the build there, and
/// otherwise where this project's do, as for `baml run`. `None` when that
/// is not Boundary.
fn destination(
    policy: &btel_settings::artifact::ArtifactTelemetry,
    project_root: &Path,
) -> Option<bex_engine::TelemetryRecording> {
    let recording = if policy.embedded.is_some() {
        // The embedded credential alone: the names a deployment binds its
        // own destination to mean nothing where the artifact is built.
        let embedded = btel_settings::artifact::ArtifactTelemetry {
            destination_overrides: btel_settings::artifact::DestinationOverrides::Default,
            ..policy.clone()
        };
        bex_engine::TelemetryRecording::from_artifact(&embedded).ok()?
    } else {
        let boundary = crate::cloud_config::Boundary::read(project_root).ok()?;
        bex_engine::TelemetryRecording::from_boundary_defaults(
            boundary.project.as_deref(),
            boundary.api_url.as_deref(),
        )?
        .with_source_upload(boundary.upload_source)
    };
    recording.registers_builds().then_some(recording)
}

/// Registers this build of `package` with Boundary now, when the artifact
/// built under `policy` or the project at `project_root` sends telemetry
/// there, and stamps `program`'s root with the build, which the artifact
/// written from it carries to its runtime. For a build that runs
/// no program (`baml pack`, `baml generate`): a failure prints a warning and
/// the build goes on.
pub(crate) fn register(
    db: &ProjectDatabase,
    package: SourceRoot,
    program: &mut bex_vm_types::Program,
    origin: BuildOrigin,
    policy: &btel_settings::artifact::ArtifactTelemetry,
    project_root: &Path,
) {
    program.set_build(None);
    let Some(recording) = destination(policy, project_root) else {
        return;
    };
    let build_id = new_build_id();
    let Some(registration) =
        describe(db, package, program, origin, build_id).and_then(|describe| describe())
    else {
        return;
    };
    program.set_build(Some(registration.build.clone()));
    if let Err(error) = recording.register_build(registration) {
        crate::reporter::print_warning(format_args!(
            "this build was not registered with Boundary: {error}"
        ));
    }
}

/// Where the package at `package_root` sits in git, or `None` when it is not
/// in a repository with a work tree and a commit at `HEAD`, or `git` cannot
/// run.
pub(crate) fn git_info(package_root: &Path) -> Option<GitInfo> {
    // `--show-toplevel` fails outside a work tree and `HEAD` fails before the
    // first commit; `--symbolic-full-name HEAD` prints `HEAD` when detached.
    let facts = git(
        package_root,
        &[
            "rev-parse",
            "--show-toplevel",
            "HEAD",
            "--symbolic-full-name",
            "HEAD",
        ],
    )?;
    let mut lines = facts.lines();
    let (Some(workdir), Some(head), Some(head_name)) = (lines.next(), lines.next(), lines.next())
    else {
        return None;
    };
    let workdir = Path::new(workdir).canonicalize().ok()?;
    let hash = match hex::decode(head).ok()? {
        bytes if bytes.len() == 20 => GitHash::Sha1(bytes.try_into().ok()?),
        bytes => GitHash::Sha256(bytes.try_into().ok()?),
    };
    let package_path = package_root
        .canonicalize()
        .ok()?
        .strip_prefix(&workdir)
        .ok()?
        .components()
        .map(|component| component.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?
        .join("/");
    let branch = head_name
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
        .or_else(ci_branch);
    let remote =
        git(&workdir, &["remote", "get-url", "origin"]).and_then(|url| https_form(url.trim_end()));
    Some(GitInfo {
        remote,
        hash,
        // A status that cannot be read proves nothing clean.
        dirty: package_is_dirty(&workdir, &package_path).unwrap_or(true),
        branch,
        package_path,
    })
}

/// Whether anything under `package_path` differs from `HEAD`: staged,
/// modified, deleted, or untracked and not ignored. Scoped to the package,
/// so unrelated edits elsewhere in the repository do not mark its build.
fn package_is_dirty(workdir: &Path, package_path: &str) -> Option<bool> {
    let pathspec = format!(":(top,literal){package_path}");
    let mut args = vec!["status", "--porcelain", "--untracked-files=normal"];
    if !package_path.is_empty() {
        args.extend(["--", &pathspec]);
    }
    git(workdir, &args).map(|changes| !changes.is_empty())
}

/// Runs read-only `git` in the repository that holds `dir` and returns its
/// stdout, or `None` when it cannot run or fails.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    // What `git rev-parse --local-env-vars` lists: each points git at a
    // repository other than the one that holds `dir` (hooks export them).
    const LOCAL_ENV_VARS: [&str; 16] = [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_OBJECT_DIRECTORY",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GRAFT_FILE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_PREFIX",
        "GIT_INTERNAL_SUPER_PREFIX",
        "GIT_SHALLOW_FILE",
        "GIT_COMMON_DIR",
    ];
    let mut command = Command::new("git");
    // `--no-optional-locks` keeps `status` from refreshing the index on disk.
    command
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for var in LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// The branch a CI checked out, for the detached `HEAD` it usually leaves.
fn ci_branch() -> Option<String> {
    [
        "GITHUB_REF_NAME",
        "CI_COMMIT_REF_NAME",
        "BUILDKITE_BRANCH",
        "CIRCLE_BRANCH",
    ]
    .into_iter()
    .find_map(|name| baml_env::os_var(name)?.into_string().ok())
    .filter(|branch| !branch.is_empty())
}

/// A remote's URL in `https` form with no credentials, so one repository is
/// one remote however it was cloned. `None` for a remote with no host (a
/// local path), which has no such form.
///
/// Reads the forms `git clone` accepts: `scheme://[user@]host[:port]/path`
/// and the scp-like `[user@]host:path`; anything else is a local path.
fn https_form(url: &str) -> Option<String> {
    let (scheme, authority, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        (Some(scheme), authority, path)
    } else {
        // git reads `host:path` as scp-like only when the colon comes before
        // any slash; otherwise, and for a Windows drive letter, it is a path.
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') || (cfg!(windows) && authority.len() == 1) {
            return None;
        }
        (None, authority, path)
    };
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    // A bracketed IPv6 host holds colons of its own.
    let (host, port) = match host_port.rfind(':') {
        Some(colon) if !host_port[colon..].contains(']') => {
            (&host_port[..colon], Some(&host_port[colon + 1..]))
        }
        _ => (host_port, None),
    };
    if host.is_empty() {
        return None;
    }
    // A port names the transport's endpoint: it carries over only from a URL
    // that already spoke HTTP.
    let speaks_http = scheme.is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    let port = port.filter(|port| speaks_http && !port.is_empty());
    let path = path.trim_start_matches('/');
    Some(match port {
        Some(port) => format!("https://{host}:{port}/{path}"),
        None => format!("https://{host}/{path}"),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn remotes_take_one_https_form_without_credentials() {
        let expected = Some("https://github.com/acme/app.git".to_owned());
        for url in [
            "git@github.com:acme/app.git",
            "github.com:acme/app.git",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@github.com:22/acme/app.git",
            "https://github.com/acme/app.git",
            "https://user:secret@github.com/acme/app.git",
            "http://github.com/acme/app.git",
            "git://github.com/acme/app.git",
        ] {
            assert_eq!(https_form(url), expected, "{url}");
        }
        assert_eq!(
            https_form("https://user:secret@git.example.com:8443/acme/app.git").as_deref(),
            Some("https://git.example.com:8443/acme/app.git")
        );
        assert_eq!(
            https_form("ssh://git@[::1]:22/acme/app.git").as_deref(),
            Some("https://[::1]/acme/app.git")
        );
        assert_eq!(
            https_form("https://[::1]:8443/acme/app.git").as_deref(),
            Some("https://[::1]:8443/acme/app.git")
        );
        assert_eq!(https_form("/srv/git/app.git"), None);
        assert_eq!(https_form("../app.git"), None);
        assert_eq!(https_form("./dir:with/colon"), None);
        assert_eq!(https_form("file:///srv/git/app.git"), None);
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(repo)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    fn head(repo: &Path) -> Vec<u8> {
        let output = Command::new("git")
            .current_dir(repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("git runs");
        let hex = String::from_utf8(output.stdout).unwrap();
        (0..hex.trim().len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    /// A repository with a committed package at `pkg/` and a committed file
    /// outside it.
    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "--quiet", "--initial-branch", "trunk"]);
        fs::create_dir_all(repo.join("pkg/baml_src")).unwrap();
        fs::write(
            repo.join("pkg/baml_src/main.baml"),
            "function f() -> int { 1 }\n",
        )
        .unwrap();
        fs::write(repo.join("README.md"), "readme\n").unwrap();
        fs::write(repo.join(".gitignore"), "target/\n").unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "--quiet", "-m", "initial"]);
        dir
    }

    #[test]
    fn a_clean_package_reports_its_commit_branch_and_path() {
        let dir = repository();
        let repo = dir.path();
        git(
            repo,
            &["remote", "add", "origin", "git@github.com:acme/app.git"],
        );
        let info = git_info(&repo.join("pkg")).expect("the package is in git");
        assert_eq!(info.hash.as_bytes(), head(repo));
        assert_eq!(info.branch.as_deref(), Some("trunk"));
        assert_eq!(info.package_path, "pkg");
        assert_eq!(
            info.remote.as_deref(),
            Some("https://github.com/acme/app.git")
        );
        assert!(!info.dirty);

        let at_root = git_info(repo).expect("the root is in git");
        assert_eq!(at_root.package_path, "");
        assert!(!at_root.dirty);
    }

    #[test]
    fn only_changes_inside_the_package_make_it_dirty() {
        let dir = repository();
        let repo = dir.path();
        let dirty = || git_info(&repo.join("pkg")).unwrap().dirty;

        fs::write(repo.join("README.md"), "edited\n").unwrap();
        fs::write(repo.join("untracked.txt"), "new\n").unwrap();
        assert!(!dirty(), "changes outside the package do not count");
        assert!(git_info(repo).unwrap().dirty, "they do for the root");

        fs::create_dir_all(repo.join("pkg/target")).unwrap();
        fs::write(repo.join("pkg/target/out"), "ignored\n").unwrap();
        assert!(!dirty(), "an ignored file is not a change");

        fs::write(repo.join("pkg/baml_src/new.baml"), "").unwrap();
        assert!(dirty(), "an untracked source file is a change");
        fs::remove_file(repo.join("pkg/baml_src/new.baml")).unwrap();
        assert!(!dirty());

        fs::write(
            repo.join("pkg/baml_src/main.baml"),
            "function f() -> int { 2 }\n",
        )
        .unwrap();
        assert!(dirty(), "a modified file is a change");
        git(repo, &["add", "pkg"]);
        assert!(dirty(), "a staged change is still ahead of the commit");
        git(repo, &["commit", "--quiet", "-m", "edit"]);
        assert!(!dirty());

        fs::remove_file(repo.join("pkg/baml_src/main.baml")).unwrap();
        assert!(dirty(), "a deleted file is a change");
    }

    #[test]
    fn a_detached_head_has_no_branch_and_a_bare_directory_no_git() {
        let dir = repository();
        let repo = dir.path();
        git(repo, &["checkout", "--quiet", "--detach"]);
        let info = git_info(&repo.join("pkg")).unwrap();
        assert_eq!(info.hash.as_bytes(), head(repo));
        // A CI's own variable may name the branch; nothing else does.
        assert_eq!(info.branch, ci_branch());
        assert_eq!(info.remote, None);

        let plain = tempfile::tempdir().unwrap();
        // The temporary directory may itself sit under a repository; only a
        // directory outside every repository proves the `None`.
        if super::git(plain.path(), &["rev-parse", "--git-dir"]).is_none() {
            assert_eq!(git_info(plain.path()), None);
        }
    }
}
