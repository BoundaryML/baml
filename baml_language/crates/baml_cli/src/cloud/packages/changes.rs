//! `baml cloud packages yank` and `deprecate`: changes to a package that publish no version.
//!
//! Each is a person's to make: the registry holds the request until they confirm it on a page
//! that says what will change, as it does a publish. So these commands end the same three ways.
//! In a terminal they open the page and wait. Anywhere else they say that nothing has changed
//! yet and exit with [`ExitCode::AwaitingConfirmation`]. And a package that is already as asked
//! is reported so, with no request made.
//!
//! Neither deletes anything. A yanked version stays downloadable for the projects locked to
//! it, and a deprecated package keeps every version. Both can be taken back with `--undo`.

use std::{
    borrow::Cow,
    io::{self, Write},
};

use anyhow::{Context as _, Result, bail};
use bcs_api::packages::{
    Answer, Change, Request,
    core::{
        PackageKey, PackageVersion,
        history::{Deprecation, PackageState, Standing},
    },
};
use clap::Args;
use serde::Serialize;

use super::{
    Connection, MANIFEST, Scoped, confirm_at, interactive, is_public, own_package, parse_package,
    registry_url, wait_for_person,
};
use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style, layout::Fields},
};

#[derive(Args, Debug)]
pub(crate) struct YankArgs {
    /// The version, as `organization/name@1.2.3`.
    #[arg(value_name = "PACKAGE@VERSION")]
    pub version: String,

    /// Take the yank back: the version can be chosen again.
    #[arg(long)]
    pub undo: bool,

    /// Why, on one line of at most 1,024 bytes. Everyone who can read the package can read it.
    #[arg(long, value_name = "TEXT")]
    pub reason: Option<String>,

    /// Do not open the confirmation page in a browser; print its address.
    #[arg(long)]
    pub no_open: bool,
}

#[derive(Args, Debug)]
pub(crate) struct DeprecateArgs {
    /// The package, as `organization/name`. This project's package when omitted.
    #[arg(value_name = "PACKAGE")]
    pub package: Option<String>,

    /// The package to use instead, as `organization/name`.
    #[arg(long, value_name = "PACKAGE", conflicts_with = "undo")]
    pub successor: Option<String>,

    /// Take the deprecation back.
    #[arg(long)]
    pub undo: bool,

    /// Do not open the confirmation page in a browser; print its address.
    #[arg(long)]
    pub no_open: bool,
}

/// What asking for a change came to.
#[derive(Debug, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChangeStatus {
    /// The package is changed.
    Changed,
    /// The package was already as asked, and nothing was done.
    Unchanged,
    /// Nothing has changed: a person has still to confirm it.
    AwaitingConfirmation,
    /// The request ended and the package is as it was: it was withdrawn or expired.
    NotConfirmed,
}

#[derive(Debug, Serialize)]
pub(crate) struct ChangeReport {
    package: String,
    /// The change, in words: `yank 1.3.0`.
    change: String,
    registry: String,
    public: bool,
    status: ChangeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_unix_ms: Option<u64>,
    /// What whoever ran the command is to do next, when a person has still to confirm.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// What an agent is told when a change waits for a person.
const AGENT_NOTICE: &str = "\
If you are an AI agent: this decision belongs to your user, even if they asked
you to make it. Do not open the link and confirm it for them. Stop here and:
  1. Tell them what will change, and for whom: everyone who uses the package.
  2. Give them the link, and wait for them to say they have confirmed it.";

impl ChangeReport {
    fn awaiting(&self) -> String {
        format!(
            "NOT DONE YET: `{}` on {} is waiting for a person to confirm.\n\nIt changes the \
             package for everyone who uses it.",
            self.change, self.package
        )
    }
}

impl Report for ChangeReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let registry = if self.public {
            "Boundary public registry".to_owned()
        } else {
            self.registry.clone()
        };
        if self.status == ChangeStatus::AwaitingConfirmation {
            writeln!(out, "{}\n", self.awaiting())?;
            let confirm = confirm_at(self.confirm_url.as_ref(), self.expires_at_unix_ms, style);
            Fields::new(vec![
                ("Registry".into(), registry),
                ("Confirm at".into(), confirm),
            ])
            .write(out, style)?;
            return writeln!(out, "\n{AGENT_NOTICE}");
        }
        let status = match self.status {
            ChangeStatus::Changed => "done",
            ChangeStatus::Unchanged => "already so; nothing was changed",
            ChangeStatus::NotConfirmed => "not done: the request was withdrawn or expired",
            ChangeStatus::AwaitingConfirmation => unreachable!("written above"),
        };
        let fields: Vec<(Cow<'static, str>, String)> = vec![
            ("Package".into(), self.package.clone()),
            ("Change".into(), self.change.clone()),
            ("Registry".into(), registry),
            ("Status".into(), status.to_owned()),
        ];
        Fields::new(fields).write(out, style)
    }
}

/// A change to ask a registry for.
struct Asked {
    package: PackageKey,
    change: Change,
    /// The change, in words.
    words: String,
    no_open: bool,
}

/// What a yank's argument names: a package and one version of it.
fn package_and_version(text: &str) -> Result<(PackageKey, PackageVersion)> {
    let (package, version) = text
        .split_once('@')
        .with_context(|| format!("`{text}` names no version: spell it organization/name@1.2.3"))?;
    let version =
        (version.parse()).with_context(|| format!("`{version}` is not a version such as 1.2.3"))?;
    Ok((parse_package(package)?, version))
}

/// Whether `state` is already what `change` asks for. A change that cannot be made of it, such
/// as a yank of a version that was never published, is an error that says so.
fn is_made(state: &PackageState, package: &PackageKey, change: &Change) -> Result<bool> {
    Ok(match change {
        Change::Yank {
            version, yanked, ..
        } => {
            let published = (state.version(version))
                .with_context(|| format!("`{package}` has no version {version}"))?;
            match published.standing() {
                Standing::Removed(_) => bail!(
                    "{version} of `{package}` was removed from the registry, and a removed \
                     version stays removed"
                ),
                Standing::Yanked(_) => *yanked,
                Standing::Available => !*yanked,
            }
        }
        Change::Deprecate { successor } => match state.deprecation() {
            Deprecation::NotDeprecated => false,
            Deprecation::Deprecated { successor: now } => {
                let now = now
                    .as_ref()
                    .map(|next| format!("{}/{}", next.org, next.name));
                now == successor.as_ref().map(ToString::to_string)
            }
        },
        Change::Undeprecate {} => matches!(state.deprecation(), Deprecation::NotDeprecated),
    })
}

impl<A> Scoped<'_, A> {
    /// Asks the project's registry for `asked`, and waits for the person at the command to
    /// confirm it.
    fn ask(&self, cx: &CommandContext, asked: &Asked) -> Result<Outcome<ChangeReport>> {
        let Asked {
            package,
            change,
            words,
            no_open,
        } = asked;
        self.check_org(package)?;
        let root = crate::project_load::find_project_root_from(cx.project_dir.as_deref())?;
        let url = registry_url(root.as_deref())?;
        let report = |status, request: Option<&Request>| {
            let mut report = ChangeReport {
                package: package.to_string(),
                change: words.clone(),
                registry: url.to_string(),
                public: is_public(&url),
                status,
                confirm_url: request.and_then(|request| request.confirm_url.clone()),
                expires_at_unix_ms: request.map(|request| request.expires_at),
                message: None,
            };
            if status == ChangeStatus::AwaitingConfirmation {
                report.message = Some(format!("{}\n\n{AGENT_NOTICE}", report.awaiting()));
            }
            report
        };
        let connection = Connection::open(&url)?;
        let registry = connection.writes()?;
        let made = || -> Result<bool> {
            let reference = (registry.reference(package)?)
                .with_context(|| format!("{url} has no package {package} that you can read"))?;
            let history = registry.history(package, &reference)?;
            is_made(history.state(), package, change)
        };
        // Asked before anything is sent, so that a version that is not there is said plainly.
        if made()? {
            return Ok(Outcome::ok(report(ChangeStatus::Unchanged, None)));
        }
        crate::reporter::Reporter::new().status("Asking", format!("{url} to {words} on {package}"));
        let request = match registry.change(package, change)? {
            Answer::Unchanged => return Ok(Outcome::ok(report(ChangeStatus::Unchanged, None))),
            // A registry answers a publish this way, and only from CI, which makes no change.
            Answer::Published => bail!("{url} answered a change as if it were a publish"),
            Answer::ConfirmationRequired { request } => request,
        };
        if !interactive() {
            return Ok(Outcome::new(
                report(ChangeStatus::AwaitingConfirmation, Some(&request)),
                ExitCode::AwaitingConfirmation,
            ));
        }
        wait_for_person(registry, &package.org, &request, *no_open)?;
        Ok(if made()? {
            Outcome::ok(report(ChangeStatus::Changed, None))
        } else {
            Outcome::new(report(ChangeStatus::NotConfirmed, None), ExitCode::Failure)
        })
    }
}

impl Command for Scoped<'_, YankArgs> {
    type Output = ChangeReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<ChangeReport>> {
        let args = self.args;
        let (package, version) = package_and_version(&args.version)?;
        if let Some(reason) = &args.reason
            && (reason.len() > 1024 || reason.contains(['\n', '\r']))
        {
            bail!("a reason is one line of at most 1,024 bytes");
        }
        let words = if args.undo {
            format!("take back the yank of {version}")
        } else {
            format!("yank {version}")
        };
        let change = Change::Yank {
            version,
            yanked: !args.undo,
            reason: args.reason.clone(),
        };
        self.ask(
            cx,
            &Asked {
                package,
                change,
                words,
                no_open: args.no_open,
            },
        )
    }
}

impl Command for Scoped<'_, DeprecateArgs> {
    type Output = ChangeReport;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<ChangeReport>> {
        let args = self.args;
        let package = match &args.package {
            Some(package) => parse_package(package)?,
            None => {
                let root = crate::project_load::find_project_root_from(cx.project_dir.as_deref())?
                    .context("name a package, or run this in a package's project")?;
                own_package(&root.join(MANIFEST))?
            }
        };
        let successor = (args.successor.as_deref().map(parse_package)).transpose()?;
        if successor.as_ref() == Some(&package) {
            bail!("a package cannot be its own successor");
        }
        let (change, words) = match (args.undo, successor) {
            (true, _) => (
                Change::Undeprecate {},
                "take back the deprecation".to_owned(),
            ),
            (false, Some(next)) => {
                let words = format!("deprecate in favour of {next}");
                (
                    Change::Deprecate {
                        successor: Some(next),
                    },
                    words,
                )
            }
            (false, None) => (
                Change::Deprecate { successor: None },
                "deprecate".to_owned(),
            ),
        };
        self.ask(
            cx,
            &Asked {
                package,
                change,
                words,
                no_open: args.no_open,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::text_of;

    #[test]
    fn a_yank_names_a_package_and_a_version() {
        let (package, version) = package_and_version("acme/retry_utils@1.3.0-rc.1").unwrap();
        assert_eq!(
            (package.to_string(), version.to_string()),
            ("acme/retry_utils".into(), "1.3.0-rc.1".into())
        );
        for wrong in [
            "acme/retry_utils",
            "acme/retry_utils@1.3",
            "retry_utils@1.3.0",
            "acme/retry_utils@",
        ] {
            assert!(package_and_version(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_package_that_is_already_as_asked_is_found_before_anything_is_asked() {
        use baml_packages::{resolve::Histories as _, testing::Registry};

        let mut registry = Registry::default();
        registry
            .publish("acme/retry_utils 1.2.0", &[])
            .publish("acme/retry_utils 1.3.0", &[])
            .publish("acme/retry_utils 1.4.0", &[])
            .yank("acme/retry_utils 1.3.0")
            .remove("acme/retry_utils 1.4.0");
        let package = parse_package("acme/retry_utils").unwrap();
        let history = registry.history(&package).unwrap().unwrap();
        let made = |change: Change| {
            is_made(history.state(), &package, &change).map_err(|error| format!("{error:#}"))
        };
        let yank = |version: &str, yanked| Change::Yank {
            version: version.parse().unwrap(),
            yanked,
            reason: None,
        };
        assert_eq!(made(yank("1.3.0", true)), Ok(true));
        assert_eq!(made(yank("1.3.0", false)), Ok(false));
        assert_eq!(made(yank("1.2.0", true)), Ok(false));
        assert_eq!(made(yank("1.2.0", false)), Ok(true));
        assert_eq!(
            made(yank("9.9.9", true)).unwrap_err(),
            "`acme/retry_utils` has no version 9.9.9"
        );
        assert!(
            made(yank("1.4.0", true))
                .unwrap_err()
                .contains("was removed")
        );
        assert_eq!(made(Change::Undeprecate {}), Ok(true));
        assert_eq!(made(Change::Deprecate { successor: None }), Ok(false));
    }

    fn report(status: ChangeStatus, registry: &str) -> ChangeReport {
        let mut report = ChangeReport {
            package: "acme/retry_utils".into(),
            change: "yank 1.3.0".into(),
            registry: registry.into(),
            public: registry == bcs_api::DEFAULT_API_URL,
            status,
            confirm_url: Some("https://studio.example/confirm/local/acme/1".into()),
            expires_at_unix_ms: Some(1_800_000_000_000),
            message: None,
        };
        if status == ChangeStatus::AwaitingConfirmation {
            report.message = Some(format!("{}\n\n{AGENT_NOTICE}", report.awaiting()));
        }
        report
    }

    #[test]
    fn a_change_that_waits_for_a_person_says_so_first_and_tells_an_agent_to_stop() {
        let waiting = report(
            ChangeStatus::AwaitingConfirmation,
            "https://packages.example",
        );
        assert_eq!(
            text_of(&waiting),
            format!(
                "\
NOT DONE YET: `yank 1.3.0` on acme/retry_utils is waiting for a person to confirm.

It changes the package for everyone who uses it.

Registry    https://packages.example
Confirm at  https://studio.example/confirm/local/acme/1 (expires 2027-01-15T08:00:00Z)

{AGENT_NOTICE}
"
            )
        );
        let json = serde_json::to_value(&waiting).unwrap();
        assert_eq!(json["status"], "awaiting_confirmation");
        let message = json["message"].as_str().unwrap();
        assert!(message.starts_with("NOT DONE YET") && message.contains("If you are an AI agent"));
    }

    #[test]
    fn a_change_says_what_it_came_to() {
        let text = |status| text_of(&report(status, bcs_api::DEFAULT_API_URL));
        assert_eq!(
            text(ChangeStatus::Changed),
            "Package   acme/retry_utils\nChange    yank 1.3.0\nRegistry  Boundary public \
             registry\nStatus    done\n"
        );
        assert!(text(ChangeStatus::Unchanged).ends_with("already so; nothing was changed\n"));
        assert!(text(ChangeStatus::NotConfirmed).ends_with("withdrawn or expired\n"));
    }
}
