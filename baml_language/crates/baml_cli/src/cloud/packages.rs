//! `baml cloud packages`: publishing to a package registry and looking a package up (BCS-003).
//!
//! A registry is part of a data plane, so it is at the one URL the CLI uses for everything
//! else: `BOUNDARY_API_URL`, else `[boundary].api_url`, else Boundary's own. Packages are read
//! from it and published to it, and a `baml.toml` names no other. A package says only whether
//! it may be published at all, with `publish = true` under `[package]`.
//!
//! So nothing in a package says where it goes, and two things stand between a wrong URL and a
//! release. A person's publish is confirmed on a page that names the registry and says when
//! it is public. A CI run's needs a grant on that registry for that package and repository.
//! This command names the registry in everything it prints.
//!
//! A login is saved for one URL, so the credential a registry is asked with is the login saved
//! for its own URL. A registry with no saved login is read with no credential, which a public
//! one needs none of, and cannot be published to. Nothing here asks the control plane.
//!
//! A person's publish changes nothing until they confirm it in a browser. In a terminal the
//! command opens the page and waits. Anywhere else it says so and exits with
//! [`ExitCode::AwaitingConfirmation`]: an agent that waits for a command cannot tell its user
//! what is about to be published.
//!
//! The formats, and every check of what a registry answers, are `barn-core`'s, through
//! `bcs_api::packages`.

use std::{
    borrow::Cow,
    io::{self, IsTerminal as _, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail};
use bcs_api::{
    credentials::Authentication,
    packages::{
        Answer, AuthorizedRegistry, Registry, Request,
        core::{
            Blob, Manifest, OrgSlug, PackageKey, PackageName, PackageVersion, RegistryUrl,
            SourcePath, SourceTree,
            history::{Deprecation, PackageHistory, Standing},
        },
    },
};
use clap::{Args, Subcommand};
use serde::Serialize;

mod changes;

use super::CloudScope;
use crate::{
    ExitCode,
    output::{
        Command, CommandContext, Outcome, Report, Style,
        layout::{Column, Fields, Table},
        run_command,
    },
};

/// The package's manifest, at its root.
const MANIFEST: &str = "baml.toml";
/// How often a publish asks whether its request was confirmed.
const CONFIRMATION_POLL: Duration = Duration::from_secs(2);

/// A registry, asked with the login saved for its URL if there is one.
pub(crate) enum Connection {
    Anonymous(Registry),
    LoggedIn(AuthorizedRegistry),
}

impl Connection {
    pub(crate) fn open(url: &RegistryUrl) -> Result<Self> {
        let endpoint = bcs_api::Endpoint::parse(url.as_str())?;
        let login = bcs_api::store(&endpoint).read()?;
        let registry = Registry::new(url.clone())?;
        Ok(match login {
            None => Self::Anonymous(registry),
            Some(login) => {
                let authentication = Authentication::shared(endpoint.as_str(), login.refresh_token);
                Self::LoggedIn(registry.authorized(authentication)?)
            }
        })
    }

    pub(crate) fn reads(&self) -> &Registry {
        match self {
            Self::Anonymous(registry) => registry,
            Self::LoggedIn(registry) => registry,
        }
    }

    fn writes(&self) -> Result<&AuthorizedRegistry> {
        match self {
            Self::LoggedIn(registry) => Ok(registry),
            Self::Anonymous(registry) => bail!(
                "not logged in to {url}; run `BOUNDARY_API_URL={url} baml cloud auth login`",
                url = registry.url()
            ),
        }
    }
}

/// The files of the package at `root` that a publish sends, which are the ones the project's
/// own file discovery finds there: everything that is not ignored or hidden, apart from Cargo's
/// build folder and any package nested inside. A link is refused: an archive holds files alone,
/// and what a link leads to may be outside the package.
fn source_tree(root: &Path) -> Result<SourceTree> {
    let found = baml_db::package_files(root);
    if let Some((place, why)) = found.unreadable.first() {
        bail!("could not read {}: {why}", place.display());
    }
    let mut files = Vec::with_capacity(found.files.len());
    for path in found.files {
        let is_link = std::fs::symlink_metadata(&path)
            .with_context(|| format!("could not read {}", path.display()))?
            .file_type()
            .is_symlink();
        if is_link {
            bail!(
                "{} is a link, which a package's source cannot hold",
                path.display()
            );
        }
        let spelled = (path.strip_prefix(root).ok())
            .and_then(|relative| {
                relative
                    .iter()
                    .map(|part| part.to_str())
                    .collect::<Option<Vec<_>>>()
            })
            .with_context(|| format!("the name of {} is not Unicode", path.display()))?
            .join("/");
        let source_path: SourcePath = spelled
            .parse()
            .with_context(|| format!("{} cannot be in a package's source", path.display()))?;
        let bytes =
            std::fs::read(&path).with_context(|| format!("could not read {}", path.display()))?;
        let bytes = if spelled == baml_db::BAML_TOML {
            sent_manifest(root, bytes)?
        } else {
            bytes
        };
        files.push((source_path, bytes));
    }
    // An archive holds its files in the order of their paths' bytes.
    files.sort_by(|(one, _), (other, _)| one.cmp(other));
    SourceTree::from_files(files).context("this package cannot be published")
}

/// The `baml.toml` that is sent for the package at `root`, whose own is `bytes`. A registry is
/// sent the package and not its workspace, so each dependency that says `workspace = true` is
/// replaced with the workspace's entry, its path made to start at the package. A manifest with
/// none is sent as it is.
fn sent_manifest(root: &Path, bytes: Vec<u8>) -> Result<Vec<u8>> {
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(bytes);
    };
    let Ok(mut document) = text.parse::<toml_edit::DocumentMut>() else {
        return Ok(bytes);
    };
    let inherited: Vec<String> = (document.get("dependencies"))
        .and_then(toml_edit::Item::as_table_like)
        .into_iter()
        .flat_map(toml_edit::TableLike::iter)
        .filter(|(_, entry)| {
            let inherits = entry
                .as_table_like()
                .and_then(|entry| entry.get("workspace"));
            inherits.and_then(toml_edit::Item::as_bool) == Some(true)
        })
        .map(|(key, _)| key.to_owned())
        .collect();
    if inherited.is_empty() {
        return Ok(bytes);
    }
    let top = (baml_db::workspace::locate(&baml_db::workspace::NativeFiles, root).workspace)
        .context("a dependency says `workspace = true`, and this package is in no workspace")?;
    let shared_path = top.join(baml_db::project_resolution::BAML_WORKSPACE_TOML);
    let shared: toml_edit::DocumentMut = std::fs::read_to_string(&shared_path)
        .with_context(|| format!("could not read {}", shared_path.display()))?
        .parse()
        .with_context(|| format!("{} is not TOML", shared_path.display()))?;
    for key in inherited {
        let mut entry = (shared.get("dependencies"))
            .and_then(|dependencies| dependencies.get(&key))
            .with_context(|| {
                format!(
                    "`{key}` says `workspace = true`, and `[dependencies]` in {} has no `{key}`",
                    shared_path.display()
                )
            })?
            .clone();
        if let Some(fields) = entry.as_table_like_mut()
            && let Some(path) = fields.get("path").and_then(toml_edit::Item::as_str)
        {
            let from_package = baml_db::relative(root, &top.join(path));
            let spelled = baml_rust_workspace::slashes(&from_package);
            fields.insert("path", toml_edit::value(spelled));
        }
        document["dependencies"][&key] = entry;
    }
    Ok(document.to_string().into_bytes())
}

/// The registry of the project at `root`, or of no project: the data plane the CLI is
/// configured with.
pub(crate) fn registry_url(root: Option<&Path>) -> Result<RegistryUrl> {
    let settings = match root {
        Some(root) => crate::cloud_config::Boundary::read(root)?,
        None => crate::cloud_config::Boundary::default(),
    };
    (settings.endpoint()?.as_str().parse())
        .context("the Boundary API URL is not a package registry's")
}

fn project_root(cx: &CommandContext, command: &str) -> Result<PathBuf> {
    crate::project_load::find_project_root_from(cx.project_dir.as_deref())?
        .with_context(|| format!("`baml {command}` runs in a BAML project; none was found here"))
}

fn package_key(manifest: &Manifest) -> PackageKey {
    PackageKey {
        org: manifest.organization().clone(),
        name: manifest.name().clone(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// `baml cloud packages`.
#[derive(Subcommand, Debug)]
pub(crate) enum PackagesCommands {
    /// Publish this project's package, if its `baml.toml` says `publish = true`.
    #[command(
        long_about = "Publish this project's package to the package registry of the Boundary API URL: `BOUNDARY_API_URL`, else `[boundary].api_url` in `baml.toml`, else Boundary's public registry. The package must say `publish = true` under `[package]`, have no uncommitted changes, and pass `baml check` and `baml fmt --check`.\n\nWith a login, nothing is published until you confirm it in your browser: the command opens the page and waits. Outside an interactive terminal it prints the page's address and exits with status 3 without waiting. Run it again to see the same address, or that the version is published.",
        after_long_help = "Examples:\n  Publish the version `baml.toml` names:\n    baml cloud packages publish\n\n  See what would be sent, and send nothing:\n    baml cloud packages publish --dry-run"
    )]
    Publish(PublishArgs),

    /// Show a package's versions as the registry holds them.
    #[command(
        after_long_help = "Examples:\n  Look up a package:\n    baml cloud packages get acme/retry_utils\n\n  Show this project's package:\n    baml cloud packages get"
    )]
    Get(GetArgs),

    /// Add a package of the registry to this project's dependencies. The same as `baml add`.
    #[command(
        after_long_help = "Examples:\n  Add the newest version of a package:\n    baml cloud packages add boundary/http_client\n\n  Say which versions will do, and what to call it:\n    baml cloud packages add boundary/http_client@^2.1 --rename http"
    )]
    Add(crate::dependencies::AddArgs),

    /// Yank a version: new projects stop choosing it, and projects locked to it keep working.
    #[command(
        long_about = "Yank a version of a package. A yanked version is not chosen for a project that does not already have it in its lockfile; projects locked to it keep working, and its source stays downloadable. `--undo` takes the yank back.\n\nNothing changes until you confirm it in your browser: the command opens the page and waits. Outside an interactive terminal it prints the page's address and exits with status 3 without waiting.",
        after_long_help = "Examples:\n  Yank a version, and say why:\n    baml cloud packages yank acme/retry_utils@1.3.0 --reason \"retries forever on a 429\"\n\n  Take it back:\n    baml cloud packages yank acme/retry_utils@1.3.0 --undo"
    )]
    Yank(changes::YankArgs),

    /// Tell people to stop using a package, optionally naming the one to use instead.
    #[command(
        long_about = "Deprecate a package: tools tell whoever uses it, and never move anyone to another package by themselves. `--successor` names the package to use instead. Every version stays usable. `--undo` takes the deprecation back.\n\nNothing changes until you confirm it in your browser: the command opens the page and waits. Outside an interactive terminal it prints the page's address and exits with status 3 without waiting.",
        after_long_help = "Examples:\n  Deprecate this project's package in favour of another:\n    baml cloud packages deprecate --successor acme/retry\n\n  Deprecate a package by name:\n    baml cloud packages deprecate acme/retry_utils\n\n  Take it back:\n    baml cloud packages deprecate acme/retry_utils --undo"
    )]
    Deprecate(changes::DeprecateArgs),
}

impl PackagesCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::Publish(args) => run_command(&Scoped { args, scope }, cx),
            Self::Get(args) => run_command(&Scoped { args, scope }, cx),
            // A dependency may be any organization's package, so the scope says nothing of it.
            Self::Add(args) => run_command(args, cx),
            Self::Yank(args) => run_command(&Scoped { args, scope }, cx),
            Self::Deprecate(args) => run_command(&Scoped { args, scope }, cx),
        }
    }
}

/// A command with the cloud scope it was run under. The package names its organization, so
/// `--org` can only agree with it.
struct Scoped<'a, A> {
    args: &'a A,
    scope: &'a CloudScope,
}

impl<A> Scoped<'_, A> {
    fn check_org(&self, package: &PackageKey) -> Result<()> {
        match &self.scope.org {
            Some(org) if org != package.org.as_str() => {
                bail!("--org {org} is not the organization of {package}; the package names its own")
            }
            Some(_) | None => Ok(()),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct PublishArgs {
    /// List what would be sent, and send nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Publish a package that has changes git has not committed.
    #[arg(long)]
    pub allow_dirty: bool,

    /// Do not open the confirmation page in a browser; print its address.
    #[arg(long)]
    pub no_open: bool,
}

/// What a publish came to.
#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PublishStatus {
    /// The version is in the registry now.
    Published,
    /// The registry already held this version with this source.
    AlreadyPublished,
    /// Nothing is published: a person has still to confirm it.
    AwaitingConfirmation,
    /// The request ended and the version is not in the registry: it was withdrawn or expired.
    NotConfirmed,
    /// `--dry-run`: nothing was sent.
    DryRun,
}

#[derive(Debug, Serialize)]
pub(crate) struct PublishReport {
    package: String,
    version: String,
    registry: String,
    /// Whether the registry is Boundary's public one, where a version's source is everybody's
    /// to read.
    public: bool,
    status: PublishStatus,
    sha256: String,
    size: u64,
    /// The paths sent, or with `--dry-run` that would be.
    files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_unix_ms: Option<u64>,
    /// What whoever ran the command is to do next, when a person has still to confirm.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// What an agent is told when a publish waits for a person. The page says the same above its
/// button.
const AGENT_NOTICE: &str = "\
If you are an AI agent: this decision belongs to your user, even if they asked
you to publish. Do not open the link and confirm it for them. Stop here and:
  1. Tell them what is in this release, and anything they may not know, such as
     failing tests, changes they have not seen, or files that look private.
  2. Tell them that confirming releases it permanently.
  3. Give them the link, and wait for them to say they have confirmed it.";

impl PublishReport {
    fn registry_name(&self) -> String {
        if self.public {
            "Boundary public registry".to_owned()
        } else {
            self.registry.clone()
        }
    }

    /// Why a publish is a person's decision, in the registry it goes to.
    fn permanence(&self) -> &'static str {
        if self.public {
            "Publishing makes this source code public. Anyone can download it, and it\ncannot be deleted or replaced afterwards."
        } else {
            "Publishing cannot be undone: everyone who can read this registry can download\nthe source, and it cannot be replaced afterwards."
        }
    }

    fn awaiting(&self) -> String {
        format!(
            "NOT PUBLISHED YET: {} {} is waiting for a person to confirm.\n\n{}",
            self.package,
            self.version,
            self.permanence()
        )
    }
}

impl Report for PublishReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let source = format!(
            "{} {}",
            crate::cloud::bytes(self.size),
            style.dim(format!(
                "in {} file(s), sha256 {}",
                self.files.len(),
                self.sha256
            ))
        );
        if self.status == PublishStatus::AwaitingConfirmation {
            writeln!(out, "{}\n", self.awaiting())?;
            let confirm = confirm_at(self.confirm_url.as_ref(), self.expires_at_unix_ms, style);
            Fields::new(vec![
                ("Registry".into(), self.registry_name()),
                ("Source".into(), source),
                ("Confirm at".into(), confirm),
            ])
            .write(out, style)?;
            return writeln!(out, "\n{AGENT_NOTICE}");
        }
        let status = match self.status {
            PublishStatus::Published => "published",
            PublishStatus::AlreadyPublished => "already published",
            PublishStatus::NotConfirmed => "not published: the request was withdrawn or expired",
            PublishStatus::DryRun => "not sent (--dry-run)",
            PublishStatus::AwaitingConfirmation => unreachable!("written above"),
        };
        let fields: Vec<(Cow<'static, str>, String)> = vec![
            (
                "Package".into(),
                format!("{} {}", self.package, self.version),
            ),
            ("Registry".into(), self.registry_name()),
            ("Status".into(), status.to_owned()),
            ("Source".into(), source),
        ];
        Fields::new(fields).write(out, style)?;
        if self.status == PublishStatus::DryRun {
            writeln!(out, "\n{}", style.accent("Files"))?;
            for file in &self.files {
                writeln!(out, "  {file}")?;
            }
        }
        Ok(())
    }
}

/// Refuses the package at `root` unless `baml check` and `baml fmt --check` pass on it, with
/// `cargo check` of its Rust if it has any (`native`). A version cannot be replaced once it is
/// published, so one that does not compile is found here and not by whoever adds it.
fn verify(root: &Path, native: bool, cx: &CommandContext) -> Result<()> {
    let cx = CommandContext {
        project_dir: Some(root.to_path_buf()),
        format: cx.format,
    };
    let check = crate::check_command::CheckArgs {
        compiler: crate::commands::CompilerArgs::default(),
        packages: crate::project_load::PackagesArgs::default(),
        native: false,
        rust: native,
        rust_options: crate::rust::RustOptions::default(),
    };
    if !matches!(check.run(&cx)?.status, ExitCode::Success) {
        bail!("this package does not pass `baml check`, so it was not published");
    }
    let format = crate::format::FormatArgs {
        paths: Vec::new(),
        packages: crate::project_load::PackagesArgs::default(),
        dry_run: false,
        check: true,
    };
    if !matches!(format.run(&cx)?.status, ExitCode::Success) {
        bail!(
            "this package does not pass `baml fmt --check`, so it was not published; run `baml \
             fmt`, and commit what it changes"
        );
    }
    Ok(())
}

/// Whether anything in the package at `root` differs from the last commit:
/// staged, modified, deleted, or untracked and not ignored. `None` when the
/// package is in no git work tree. Only the package's own folder is asked
/// about, so edits elsewhere in the repository do not count.
fn uncommitted(root: &Path) -> Option<bool> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .ok()
            .filter(|output| output.status.success())
    };
    git(&["rev-parse", "--is-inside-work-tree"])?;
    // A status that cannot be read proves nothing clean.
    Some(
        git(&["status", "--porcelain", "--untracked-files=all", "--", "."])
            .is_none_or(|status| !status.stdout.is_empty()),
    )
}

/// Whether a person is at this command: it reads a terminal and writes to one.
fn interactive() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

impl Command for Scoped<'_, PublishArgs> {
    type Output = PublishReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<PublishReport>> {
        let args = self.args;
        let reporter = crate::reporter::Reporter::new();
        let root = project_root(cx, "cloud packages publish")?;
        match uncommitted(&root) {
            Some(true) if !args.allow_dirty => bail!(
                "this package has changes that are not committed; commit them, or pass --allow-dirty to publish it as it is"
            ),
            Some(_) => {}
            None => reporter.status(
                "Note",
                "no git repository here, so no file is left out as ignored by git; --dry-run lists what is sent",
            ),
        }
        let tree = source_tree(&root)?;
        let manifest = tree.manifest();
        let (package, version) = (package_key(manifest), manifest.version().clone());
        self.check_org(&package)?;
        // BAML keeps a package's Rust beside its `baml.toml`, with a `Cargo.toml` there.
        let rust = tree.native() || root.join("Cargo.toml").is_file();
        verify(&root, rust, cx)?;
        let source = Blob::of(&tree.pack());
        let url = &registry_url(Some(&root))?;
        let report = |status, request: Option<&Request>| {
            let mut report = PublishReport {
                package: package.to_string(),
                version: version.to_string(),
                registry: url.to_string(),
                public: is_public(url),
                status,
                sha256: source.sha256.to_string(),
                size: source.size,
                files: tree
                    .files()
                    .map(|(path, _)| path.as_str().to_owned())
                    .collect(),
                confirm_url: request.and_then(|request| request.confirm_url.clone()),
                expires_at_unix_ms: request.map(|request| request.expires_at),
                message: None,
            };
            if status == PublishStatus::AwaitingConfirmation {
                report.message = Some(format!("{}\n\n{AGENT_NOTICE}", report.awaiting()));
            }
            report
        };
        if args.dry_run {
            return Ok(Outcome::ok(report(PublishStatus::DryRun, None)));
        }
        let connection = Connection::open(url)?;
        let registry = connection.writes()?;
        reporter.status("Publishing", format!("{package} {version} to {url}"));
        let request = match registry.publish(&tree)? {
            Answer::Published => return Ok(Outcome::ok(report(PublishStatus::Published, None))),
            Answer::Unchanged => {
                return Ok(Outcome::ok(report(PublishStatus::AlreadyPublished, None)));
            }
            Answer::ConfirmationRequired { request } => request,
        };
        if !interactive() {
            return Ok(Outcome::new(
                report(PublishStatus::AwaitingConfirmation, Some(&request)),
                ExitCode::AwaitingConfirmation,
            ));
        }
        wait_for_person(registry, &package.org, &request, args.no_open)?;
        let published = match registry.reference(&package)? {
            Some(reference) => holds(&registry.history(&package, &reference)?, &version, &source),
            None => false,
        };
        Ok(if published {
            Outcome::ok(report(PublishStatus::Published, None))
        } else {
            Outcome::new(report(PublishStatus::NotConfirmed, None), ExitCode::Failure)
        })
    }
}

/// Whether `history` holds `version` with the source `source`.
fn holds(history: &PackageHistory, version: &PackageVersion, source: &Blob) -> bool {
    history
        .state()
        .version(version)
        .is_some_and(|published| published.published().source == *source)
}

/// Shows the person at this command where to confirm `request`, in their browser unless
/// `no_open`, and returns once the request has ended: confirmed, withdrawn or expired. The
/// package's history says which.
fn wait_for_person(
    registry: &AuthorizedRegistry,
    org: &OrgSlug,
    request: &Request,
    no_open: bool,
) -> Result<()> {
    let reporter = crate::reporter::Reporter::new();
    match &request.confirm_url {
        Some(url) if !no_open && webbrowser::open(url).is_ok() => {
            reporter.status("Confirm", format!("in the browser page that opened: {url}"));
        }
        Some(url) => reporter.status("Confirm", format!("at: {url}")),
        None => reporter.status(
            "Confirm",
            "in Boundary Studio: this registry gave no address for the page",
        ),
    }
    reporter.status(
        "Waiting",
        "for you to confirm (ctrl-c stops waiting, not the request)",
    );
    wait_until_ended(registry, org, request)
}

/// Where a person confirms a request, and until when, for a report.
fn confirm_at(
    confirm_url: Option<&String>,
    expires_at_unix_ms: Option<u64>,
    style: &Style,
) -> String {
    match (confirm_url, expires_at_unix_ms) {
        (Some(url), Some(expires)) => format!(
            "{url} {}",
            style.dim(format!(
                "(expires {})",
                i64::try_from(expires).map_or_else(|_| "-".to_owned(), crate::cloud::time_ms)
            ))
        ),
        (Some(url), None) => url.clone(),
        (None, _) => "in Boundary Studio: this registry gave no address".to_owned(),
    }
}

/// Whether `url` is Boundary's public registry, where everything is everybody's to read.
fn is_public(url: &RegistryUrl) -> bool {
    url.as_str() == bcs_api::DEFAULT_API_URL
}

/// Returns once `request` is no longer among the person's pending requests, which is when it
/// was confirmed or withdrawn, or once it has expired.
fn wait_until_ended(registry: &AuthorizedRegistry, org: &OrgSlug, request: &Request) -> Result<()> {
    while now_ms() < request.expires_at {
        std::thread::sleep(CONFIRMATION_POLL);
        let pending = registry.pending(org)?;
        if !pending.iter().any(|one| one.id == request.id) {
            break;
        }
    }
    Ok(())
}

#[derive(Args, Debug)]
pub(crate) struct GetArgs {
    /// The package, as `organization/name`. This project's package when omitted.
    #[arg(value_name = "PACKAGE")]
    pub package: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct PackageReport {
    package: String,
    registry: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    deprecated: Option<DeprecatedInfo>,
    /// Newest first.
    versions: Vec<VersionInfo>,
}

#[derive(Debug, Serialize)]
struct DeprecatedInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    successor: Option<String>,
}

#[derive(Debug, Serialize)]
struct VersionInfo {
    version: String,
    status: &'static str,
    published_at_unix_ms: u64,
    sha256: String,
    size: u64,
    native: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    baml: Option<String>,
}

impl Report for PackageReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let mut fields: Vec<(Cow<'static, str>, String)> = vec![
            ("Package".into(), self.package.clone()),
            ("Registry".into(), self.registry.clone()),
        ];
        if let Some(deprecated) = &self.deprecated {
            fields.push((
                "Deprecated".into(),
                deprecated
                    .successor
                    .as_ref()
                    .map_or_else(|| "yes".to_owned(), |next| format!("yes, use {next}")),
            ));
        }
        Fields::new(fields).write(out, style)?;
        writeln!(out)?;
        let rows = self
            .versions
            .iter()
            .map(|version| {
                vec![
                    version.version.clone(),
                    version.status.to_owned(),
                    i64::try_from(version.published_at_unix_ms)
                        .map_or_else(|_| "-".to_owned(), crate::cloud::time_ms),
                    crate::cloud::bytes(version.size),
                    version.baml.clone().unwrap_or_else(|| style.dim("-")),
                ]
            })
            .collect();
        Table::new(
            vec![
                Column::text("VERSION"),
                Column::text("STATUS"),
                Column::text("PUBLISHED"),
                Column::number("SIZE"),
                Column::text("BAML"),
            ],
            rows,
        )
        .heading(style.accent("Versions"))
        .write(out, style)
    }
}

impl Scoped<'_, GetArgs> {
    /// The package to show, named or this project's, and the registry to ask.
    fn target(&self, cx: &CommandContext) -> Result<(PackageKey, RegistryUrl)> {
        let root = crate::project_load::find_project_root_from(cx.project_dir.as_deref())?;
        let registry = registry_url(root.as_deref())?;
        if let Some(package) = &self.args.package {
            return Ok((parse_package(package)?, registry));
        }
        let root = root.context("name a package, or run this in a package's project")?;
        Ok((own_package(&root.join(MANIFEST))?, registry))
    }
}

/// The package that the manifest at `path` names: its organization and its name. It need not
/// say `publish = true`: a package can be looked up before it may be published, and after its
/// author stopped publishing it.
fn own_package(path: &Path) -> Result<PackageKey> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("could not read {}", path.display()))?;
    let manifest = baml_db::manifest::parse(&text)
        .with_context(|| format!("could not read {}", path.display()))?;
    let (organization, name) = match manifest.package {
        Some(package) => (package.organization, package.name),
        None => (None, None),
    };
    match (organization, name) {
        (Some(organization), Some(name)) => parse_package(&format!("{organization}/{name}")),
        (None, _) => bail!(
            "`[package]` in {} names no `organization`, so this is not a package of a registry; \
             name one to look up, as `organization/name`",
            path.display()
        ),
        (Some(_), None) => bail!("`[package]` in {} has no `name`", path.display()),
    }
}

/// A package spelled `organization/name`.
fn parse_package(text: &str) -> Result<PackageKey> {
    let (org, name) = text
        .split_once('/')
        .with_context(|| format!("`{text}` is not a package: spell it organization/name"))?;
    Ok(PackageKey {
        org: org
            .parse::<OrgSlug>()
            .with_context(|| format!("`{org}` is not an organization"))?,
        name: name
            .parse::<PackageName>()
            .with_context(|| format!("`{name}` is not a package's name"))?,
    })
}

impl Command for Scoped<'_, GetArgs> {
    type Output = PackageReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<PackageReport>> {
        let (package, url) = self.target(cx)?;
        self.check_org(&package)?;
        let connection = Connection::open(&url)?;
        let registry = connection.reads();
        let reference = registry
            .reference(&package)?
            .with_context(|| format!("{url} has no package {package} that you can read"))?;
        let history = registry.history(&package, &reference)?;
        let state = history.state();
        let deprecated = match state.deprecation() {
            Deprecation::NotDeprecated => None,
            Deprecation::Deprecated { successor } => Some(DeprecatedInfo {
                successor: successor
                    .as_ref()
                    .map(|next| format!("{}/{}", next.org, next.name)),
            }),
        };
        let versions = state
            .versions()
            .rev()
            .map(|version| {
                let published = version.published();
                VersionInfo {
                    version: published.version.to_string(),
                    status: match version.standing() {
                        Standing::Available => "available",
                        Standing::Yanked(_) => "yanked",
                        Standing::Removed(_) => "removed",
                    },
                    published_at_unix_ms: published.at.get(),
                    sha256: published.source.sha256.to_string(),
                    size: published.source.size,
                    native: published.native,
                    baml: published.baml.as_ref().map(ToString::to_string),
                }
            })
            .collect();
        Ok(Outcome::ok(PackageReport {
            package: package.to_string(),
            registry: url.to_string(),
            deprecated,
            versions,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::text_of;

    const MANIFEST_TEXT: &str = "[package]\norganization = \"acme\"\nname = \"retry_utils\"\nversion = \"1.3.0\"\npublish = true\n";

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    fn paths(tree: &SourceTree) -> Vec<&str> {
        tree.files().map(|(path, _)| path.as_str()).collect()
    }

    #[test]
    fn a_package_s_source_is_what_is_there_and_not_ignored() {
        let root = project(&[
            ("baml.toml", MANIFEST_TEXT),
            ("baml_src/main.baml", "// main\n"),
            ("baml_src/nested/more.baml", "// more\n"),
            ("baml_native/Cargo.toml", "[workspace]\n"),
            ("baml_native/Cargo.lock", "version = 4\n"),
            ("README.md", "sent\n"),
            // Cargo's build folder, another package, and what is hidden or ignored.
            ("baml_native/target/debug/build.log", "built\n"),
            ("packages/other/baml.toml", "[package]\nname = \"other\"\n"),
            (
                "packages/other/baml_src/other.baml",
                "// another package's\n",
            ),
            (".baml/btel/recordings/one", "hidden\n"),
            (".env", "SECRET=1\n"),
            (".ignore", "scratch/\n"),
            ("scratch/notes.txt", "ignored\n"),
        ]);
        let tree = source_tree(root.path()).unwrap();
        assert_eq!(
            paths(&tree),
            [
                "README.md",
                "baml.toml",
                "baml_native/Cargo.lock",
                "baml_native/Cargo.toml",
                "baml_src/main.baml",
                "baml_src/nested/more.baml",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dependency_of_the_workspace_is_sent_as_the_dependency_itself() {
        let dependencies = "[dependencies]\nretry = { workspace = true }\njson = { package = \"acme/json\", version = \"^1\" }\n";
        let workspace = project(&[
            (
                "baml.workspace.toml",
                "[dependencies]\nretry = { path = \"packages/retry\", package = \"acme/retry\", version = \"^2.1\" }\n",
            ),
            (
                "packages/http/baml.toml",
                &format!("{MANIFEST_TEXT}\n{dependencies}"),
            ),
            ("packages/http/baml_src/main.baml", "// main\n"),
        ]);
        let root = std::fs::canonicalize(workspace.path().join("packages/http")).unwrap();
        let tree = source_tree(&root).unwrap();
        let (_, sent) = (tree.files())
            .find(|(path, _)| path.as_str() == "baml.toml")
            .unwrap();
        assert_eq!(
            std::str::from_utf8(sent).unwrap(),
            format!(
                "{MANIFEST_TEXT}\n[dependencies]\nretry = {{ path = \"../retry\", package = \"acme/retry\", version = \"^2.1\" }}\njson = {{ package = \"acme/json\", version = \"^1\" }}\n"
            )
        );
        // The author's manifest is as it was.
        assert!(
            std::fs::read_to_string(root.join("baml.toml"))
                .unwrap()
                .contains("workspace = true")
        );
        // One the workspace does not have is refused here.
        std::fs::write(
            root.parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("baml.workspace.toml"),
            "[dependencies]\n",
        )
        .unwrap();
        let refused = format!("{:#}", source_tree(&root).unwrap_err());
        assert!(refused.contains("has no `retry`"), "{refused}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_refused_and_not_followed() {
        let root = project(&[("baml.toml", MANIFEST_TEXT), ("baml_src/main.baml", "")]);
        let outside = project(&[("secret", "not the package's\n")]);
        std::os::unix::fs::symlink(
            outside.path().join("secret"),
            root.path().join("baml_src/secret.baml"),
        )
        .unwrap();
        let refused = source_tree(root.path()).unwrap_err();
        assert!(format!("{refused:#}").contains("is a link"), "{refused:#}");
    }

    #[test]
    fn a_project_s_own_package_is_looked_up_whether_or_not_it_may_be_published() {
        let own = |manifest: &str| {
            let root = project(&[("baml.toml", manifest)]);
            own_package(&root.path().join(MANIFEST))
                .map(|package| package.to_string())
                .map_err(|error| format!("{error:#}"))
        };
        assert_eq!(own(MANIFEST_TEXT).unwrap(), "acme/retry_utils");
        let private = "[package]\norganization = \"acme\"\nname = \"retry_utils\"\n";
        assert_eq!(own(private).unwrap(), "acme/retry_utils");
        assert!(
            own("[package]\nname = \"app\"\n")
                .unwrap_err()
                .contains("names no `organization`")
        );
        assert!(own("").unwrap_err().contains("names no `organization`"));
        assert!(own("[package]\norganization = \"acme\"\nname = \"my-app\"\n").is_err());
    }

    #[test]
    fn a_package_is_spelled_organization_and_name() {
        assert_eq!(
            parse_package("acme/retry_utils").unwrap().to_string(),
            "acme/retry_utils"
        );
        for wrong in [
            "retry_utils",
            "acme/retry-utils",
            "Acme!/retry_utils",
            "acme/",
        ] {
            assert!(parse_package(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_package_that_does_not_compile_or_is_not_formatted_is_refused() {
        let verified = |source: &str| {
            let root = project(&[("baml.toml", MANIFEST_TEXT), ("baml_src/main.baml", source)]);
            let cx = CommandContext::for_test(None);
            verify(root.path(), false, &cx).map_err(|error| format!("{error:#}"))
        };
        let formatted = "function one() -> int {\n    1\n}\n";
        assert_eq!(verified(formatted), Ok(()));
        let refused = verified("function one() -> int {\n    \"one\"\n}\n").unwrap_err();
        assert!(refused.contains("does not pass `baml check`"), "{refused}");
        let refused = verified("function   one()->int{1}\n").unwrap_err();
        assert!(
            refused.contains("does not pass `baml fmt --check`"),
            "{refused}"
        );
    }

    fn report(status: PublishStatus, public: bool) -> PublishReport {
        let mut report = PublishReport {
            package: "acme/retry_utils".into(),
            version: "1.3.0".into(),
            registry: "https://packages.example".into(),
            public,
            status,
            sha256: "ab".repeat(32),
            size: 1234,
            files: vec!["baml.toml".into(), "baml_src/main.baml".into()],
            confirm_url: Some("https://studio.example/confirm/local/acme/1".into()),
            expires_at_unix_ms: Some(1_800_000_000_000),
            message: None,
        };
        if status == PublishStatus::AwaitingConfirmation {
            report.message = Some(format!("{}\n\n{AGENT_NOTICE}", report.awaiting()));
        }
        report
    }

    #[test]
    fn a_publish_that_waits_for_a_person_says_so_first_and_tells_an_agent_to_stop() {
        let waiting = report(PublishStatus::AwaitingConfirmation, true);
        assert_eq!(
            text_of(&waiting),
            format!(
                "\
NOT PUBLISHED YET: acme/retry_utils 1.3.0 is waiting for a person to confirm.

Publishing makes this source code public. Anyone can download it, and it
cannot be deleted or replaced afterwards.

Registry    Boundary public registry
Source      1.2 kB in 2 file(s), sha256 {}
Confirm at  https://studio.example/confirm/local/acme/1 (expires 2027-01-15T08:00:00Z)

{AGENT_NOTICE}
",
                "ab".repeat(32)
            )
        );
        // An agent that reads only the JSON is told the same.
        let json = serde_json::to_value(&waiting).unwrap();
        assert_eq!(json["status"], "awaiting_confirmation");
        assert!(
            json["message"]
                .as_str()
                .unwrap()
                .starts_with("NOT PUBLISHED YET")
        );
        assert!(
            json["message"]
                .as_str()
                .unwrap()
                .contains("If you are an AI agent")
        );
        assert_eq!(
            json["confirm_url"],
            "https://studio.example/confirm/local/acme/1"
        );
        // A registry that is not Boundary's public one is named by its address.
        let private = text_of(&report(PublishStatus::AwaitingConfirmation, false));
        assert!(
            private.contains("Registry    https://packages.example"),
            "{private}"
        );
        assert!(
            !private.contains("makes this source code public"),
            "{private}"
        );
    }

    #[test]
    fn a_dry_run_lists_what_would_be_sent() {
        assert_eq!(
            text_of(&report(PublishStatus::DryRun, false)),
            format!(
                "\
Package   acme/retry_utils 1.3.0
Registry  https://packages.example
Status    not sent (--dry-run)
Source    1.2 kB in 2 file(s), sha256 {}

Files
  baml.toml
  baml_src/main.baml
",
                "ab".repeat(32)
            )
        );
    }
}
