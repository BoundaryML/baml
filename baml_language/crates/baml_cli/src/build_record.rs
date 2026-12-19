use std::path::Path;

use baml_db::{ProjectDatabase, SourceRoot};
use bex_project::build::{BuildFacts, new_build_id, program_record, registration, unix_now_ns};
use btel_types::{BuildOrigin, BuildRegistration, GitHash, GitInfo};
use gix::bstr::{BString, ByteSlice};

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
            git: git_info(db.root_directory(package)),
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

fn destination(
    policy: &btel_settings::artifact::ArtifactTelemetry,
    project_root: &Path,
) -> Option<bex_engine::TelemetryRecording> {
    let recording = if policy.embedded.is_some() {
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

pub(crate) fn git_info(package_root: &Path) -> Option<GitInfo> {
    let repo = gix::discover(package_root).ok()?;
    let workdir = repo.workdir()?.canonicalize().ok()?;
    let head = repo.head_id().ok()?;
    let hash = match head.as_bytes() {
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
    let branch = repo
        .head_name()
        .ok()
        .flatten()
        .map(|name| name.shorten().to_string())
        .or_else(ci_branch);
    let remote = repo
        .find_remote("origin")
        .ok()
        .and_then(|origin| https_form(origin.url(gix::remote::Direction::Fetch)?));
    Some(GitInfo {
        remote,
        hash,
        dirty: package_is_dirty(&repo, &package_path).unwrap_or(true),
        branch,
        package_path,
    })
}

fn package_is_dirty(repo: &gix::Repository, package_path: &str) -> Option<bool> {
    let patterns: Vec<BString> = if package_path.is_empty() {
        Vec::new()
    } else {
        vec![format!(":(top,literal){package_path}").into()]
    };
    let mut changes = repo
        .status(gix::progress::Discard)
        .ok()?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .into_iter(patterns)
        .ok()?;
    match changes.next() {
        None => Some(false),
        Some(Ok(_)) => Some(true),
        Some(Err(_)) => None,
    }
}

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

fn https_form(url: &gix::Url) -> Option<String> {
    let host = url.host.as_deref()?;
    let port = match url.scheme {
        gix::url::Scheme::Http | gix::url::Scheme::Https => url.port,
        _ => None,
    };
    let path = url.path.to_str().ok()?.trim_start_matches('/');
    Some(match port {
        Some(port) => format!("https://{host}:{port}/{path}"),
        None => format!("https://{host}/{path}"),
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use super::*;

    fn https(url: &str) -> Option<String> {
        https_form(&gix::url::parse(url.as_bytes().as_bstr()).unwrap())
    }

    #[test]
    fn remotes_take_one_https_form_without_credentials() {
        let expected = Some("https://github.com/acme/app.git".to_owned());
        for url in [
            "git@github.com:acme/app.git",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@github.com:22/acme/app.git",
            "https://github.com/acme/app.git",
            "https://user:secret@github.com/acme/app.git",
            "http://github.com/acme/app.git",
            "git://github.com/acme/app.git",
        ] {
            assert_eq!(https(url), expected, "{url}");
        }
        assert_eq!(
            https("https://user:secret@git.example.com:8443/acme/app.git").as_deref(),
            Some("https://git.example.com:8443/acme/app.git")
        );
        assert_eq!(https("/srv/git/app.git"), None);
        assert_eq!(https("file:///srv/git/app.git"), None);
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
        assert_eq!(info.branch, ci_branch());
        assert_eq!(info.remote, None);

        let plain = tempfile::tempdir().unwrap();
        if gix::discover(plain.path()).is_err() {
            assert_eq!(git_info(plain.path()), None);
        }
    }
}
