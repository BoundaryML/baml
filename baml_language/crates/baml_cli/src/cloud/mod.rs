//! `baml cloud`: the Boundary Cloud resources a saved login manages (BEP-086).
//!
//! Resources are `<noun> <verb>`. `--org`, `--project` and `--env` pick what a
//! command acts on, by name or ID; their defaults come from `BOUNDARY_PROJECT`
//! and `[boundary].project` in `baml.toml`. Names become IDs through the
//! login's session, which lists every organization, project and environment
//! the user can reach.

use std::{
    cell::OnceCell,
    io::{self, Write},
};

use anyhow::{Context as _, Result, bail};
use bcs_api::cloud::organizations::{Environment, Organization, Project, Readiness, Session};
use clap::Args;
use serde::Serialize;

use crate::{
    ExitCode,
    access::{AccessRule, Pass},
    output::{
        Command, CommandContext, Outcome, Report, Style,
        layout::{self, Column, Fields, Table},
        run_command,
    },
};

pub(crate) mod dashboards;
pub(crate) mod members;
pub(crate) mod organizations;
pub(crate) mod usage;

/// What a cloud command acts on. Defaults come from `BOUNDARY_PROJECT` and
/// `[boundary].project` in `baml.toml`.
#[derive(Debug, Args, Clone, Default)]
pub(crate) struct CloudScope {
    /// Boundary Cloud organization, by handle or ID.
    #[arg(long, global = true, value_name = "ORG")]
    pub org: Option<String>,

    /// Boundary Cloud project, by name or ID; `org_handle/project_name` also picks the organization.
    #[arg(long, global = true, value_name = "PROJECT")]
    pub project: Option<String>,

    /// Boundary Cloud environment, by name or ID.
    #[arg(long, global = true, value_name = "ENV")]
    pub env: Option<String>,
}

impl CloudScope {
    /// `--project` as `org_handle/project_name` when `--org` supplies the
    /// organization, for the routes that take the pair as one string. Without
    /// a session, `--org` and the project's organization must be spelled the
    /// same.
    pub(crate) fn qualified_project(&self) -> Result<Option<String>> {
        let (Some(org), Some(project)) = (&self.org, &self.project) else {
            return Ok(self.project.clone());
        };
        match ProjectName::parse(project).org {
            None => Ok(Some(format!("{org}/{project}"))),
            Some(project_org) if project_org == *org => Ok(Some(project.clone())),
            Some(_) => bail!("--org {org} and --project {project} name different organizations"),
        }
    }

    /// This scope with `org` in place of `--org`, when a command names one.
    pub(crate) fn with_org(&self, org: Option<&str>) -> Self {
        Self {
            org: org.map(str::to_owned).or_else(|| self.org.clone()),
            ..self.clone()
        }
    }

    /// This scope with `project` in place of `--project`, when a command names one.
    pub(crate) fn with_project(&self, project: Option<&str>) -> Self {
        Self {
            project: project.map(str::to_owned).or_else(|| self.project.clone()),
            ..self.clone()
        }
    }

    /// This scope with `env` in place of `--env`, when a command names one.
    pub(crate) fn with_env(&self, env: Option<&str>) -> Self {
        Self {
            env: env.map(str::to_owned).or_else(|| self.env.clone()),
            ..self.clone()
        }
    }

    /// Whether `default` (`org_handle/project_name`) is the project under
    /// these flags: `--project` is absent, and `--org` is absent or names the
    /// default's organization. Without a session, `--org` and the default's
    /// organization must be spelled the same.
    pub(crate) fn default_applies(&self, default: &str) -> bool {
        self.project.is_none()
            && self
                .org
                .as_deref()
                .is_none_or(|org| ProjectName::parse(default).org.as_deref() == Some(org))
    }

    /// The project a query runs against, as one string: `--project`, else
    /// `default` when it applies. `--org` alone does not pick a project.
    pub(crate) fn query_project(&self, default: Option<String>) -> Result<Option<String>> {
        if let Some(project) = self.qualified_project()? {
            return Ok(Some(project));
        }
        match (&self.org, default) {
            (None, default) => Ok(default),
            (Some(_), Some(default)) if self.default_applies(&default) => Ok(Some(default)),
            (Some(org), Some(default)) => bail!(
                "the default project {default} is not in --org {org}; pick one with --project"
            ),
            (Some(org), None) => bail!("pick a project in --org {org} with --project"),
        }
    }

    fn selection(&self, default_project: Option<&str>) -> Selection {
        Selection {
            org: self.org.clone(),
            project: self.project.as_deref().map(ProjectName::parse),
            default: default_project.map(ProjectName::parse),
        }
    }
}

/// What the flags and the default project name, before the session resolves
/// handles and IDs.
#[derive(Debug, PartialEq, Eq)]
struct Selection {
    org: Option<String>,
    project: Option<ProjectName>,
    /// From `BOUNDARY_PROJECT` or `[boundary].project`.
    default: Option<ProjectName>,
}

/// A project as `project_name` or `org_handle/project_name`.
#[derive(Debug, PartialEq, Eq)]
struct ProjectName {
    org: Option<String>,
    name: String,
}

impl ProjectName {
    fn parse(project: &str) -> Self {
        match project.split_once('/') {
            Some((org, name)) => Self {
                org: Some(org.to_owned()),
                name: name.to_owned(),
            },
            None => Self {
                org: None,
                name: project.to_owned(),
            },
        }
    }
}

/// The organization `selection` picks and the project it names there, if any.
/// Organizations compare by ID, so a handle and an ID for one organization agree.
fn resolve<'s>(
    session: &'s Session,
    selection: &'s Selection,
) -> Result<(&'s Organization, Option<&'s str>)> {
    let named = |org: Option<&str>| {
        org.map(|org| select_organization(session, Some(org)))
            .transpose()
    };
    let flag = named(selection.org.as_deref())?;
    let default = selection.default.as_ref();
    let default_org = default.and_then(|default| default.org.as_deref());
    if let Some(project) = &selection.project {
        let project_org = named(project.org.as_deref())?;
        if let (Some(flag), Some(project_org)) = (flag, project_org)
            && flag.id != project_org.id
        {
            bail!(
                "--org {} and --project {}/{} name different organizations",
                selection.org.as_deref().unwrap_or_default(),
                project.org.as_deref().unwrap_or_default(),
                project.name
            );
        }
        let organization = match flag.or(project_org) {
            Some(organization) => organization,
            None => select_organization(session, default_org)?,
        };
        return Ok((organization, Some(&project.name)));
    }
    let default_project = default.map(|default| default.name.as_str());
    match flag {
        None => Ok((select_organization(session, default_org)?, default_project)),
        // The default project belongs to the default organization only.
        Some(flag) => {
            let same = default_org
                .and_then(|org| select_organization(session, Some(org)).ok())
                .is_some_and(|org| org.id == flag.id);
            Ok((flag, default_project.filter(|_| same)))
        }
    }
}

/// A logged-in connection to the control plane and what the command's scope
/// selects there.
pub(crate) struct Cloud<'a> {
    pub client: bcs_api::CloudClient,
    api: bcs_api::Endpoint,
    scope: &'a CloudScope,
    selection: Selection,
    session: OnceCell<Session>,
}

impl<'a> Cloud<'a> {
    fn connect(cx: &CommandContext, scope: &'a CloudScope) -> Result<Self> {
        let root = crate::project_load::find_project_root_from(cx.project_dir.as_deref())?;
        let settings = match root.as_deref() {
            Some(root) => crate::cloud_config::Boundary::read(root)?,
            None => crate::cloud_config::Boundary::default(),
        };
        let api = settings.endpoint()?;
        let services = bcs_api::services_endpoint(&api)?;
        let login = bcs_api::store(&api)
            .read()?
            .ok_or(bcs_api::Error::MissingCredentials)?;
        let default_project = baml_env::string_var("BOUNDARY_PROJECT")?.or(settings.project);
        Ok(Self {
            client: bcs_api::CloudClient::new(services, bcs_api::Client::new(api.clone())?, login),
            api,
            scope,
            selection: scope.selection(default_project.as_deref()),
            session: OnceCell::new(),
        })
    }

    /// The Studio that links point at, if the API endpoint has one.
    pub(crate) fn studio(&self) -> Result<Option<Studio>> {
        Ok(bcs_api::studio_endpoint(&self.api)?.map(Studio))
    }

    /// Everything the login can reach. Fetched once per command.
    pub(crate) fn session(&self) -> Result<&Session> {
        if self.session.get().is_none() {
            // A second `set` cannot happen: nothing else holds `self` here.
            let _ = self.session.set(self.client.session()?);
        }
        Ok(self.session.get().expect("the session was just set"))
    }

    pub(crate) fn organization(&self) -> Result<&Organization> {
        Ok(resolve(self.session()?, &self.selection)?.0)
    }

    pub(crate) fn project(&self) -> Result<&Project> {
        let (organization, project) = resolve(self.session()?, &self.selection)?;
        select_project(organization, project)
    }

    /// Fails unless the project `project_id` is the selected project, or in
    /// the selected organization when no project is selected. With nothing
    /// selected by flags or default, any project passes.
    pub(crate) fn require_selected(&self, project_id: &str, what: &str) -> Result<()> {
        let selection = &self.selection;
        if selection.org.is_none() && selection.project.is_none() && selection.default.is_none() {
            return Ok(());
        }
        let (organization, project) = resolve(self.session()?, selection)?;
        match project {
            Some(project) => {
                let project = select_project(organization, Some(project))?;
                if project.id != project_id {
                    bail!("{what} is not in project `{}`", project.name);
                }
            }
            None => {
                if !organization
                    .projects
                    .iter()
                    .any(|project| project.id == project_id)
                {
                    bail!("{what} is not in organization `{}`", organization.name);
                }
            }
        }
        Ok(())
    }

    /// The environment `--env` names, if it was passed.
    pub(crate) fn environment(&self) -> Result<Option<&Environment>> {
        self.scope
            .env
            .as_deref()
            .map(|name| self.environment_named(name))
            .transpose()
    }

    /// The environment `--env` names, or the project's only one.
    pub(crate) fn selected_environment(&self) -> Result<&Environment> {
        select_environment(self.project()?, self.scope.env.as_deref())
    }

    /// An environment of the selected project, by name or ID.
    pub(crate) fn environment_named(&self, name: &str) -> Result<&Environment> {
        select_environment(self.project()?, Some(name))
    }
}

/// Boundary Studio, the web console.
pub(crate) struct Studio(bcs_api::Endpoint);

impl Studio {
    /// The Studio page at `segments`, each escaped as one path segment.
    pub(crate) fn link(&self, segments: &[&str]) -> Result<String> {
        let mut url = reqwest::Url::parse(self.0.as_str())?;
        url.path_segments_mut()
            .map_err(|()| anyhow::anyhow!("the Studio URL must be a base URL"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url.into())
    }
}

fn select_environment<'p>(project: &'p Project, name: Option<&str>) -> Result<&'p Environment> {
    let available = || names(project.environments.iter().map(|e| e.name.as_str()));
    match name {
        Some(name) => project
            .environments
            .iter()
            .find(|environment| environment.id == name || environment.name == name)
            .with_context(|| {
                format!(
                    "project `{}` has no environment `{name}`; it has: {}",
                    project.name,
                    available()
                )
            }),
        None => match project.environments.as_slice() {
            [environment] => Ok(environment),
            [] => bail!(
                "project `{}` has no environments; create one with `baml cloud envs create`",
                project.name
            ),
            _ => bail!(
                "project `{}` has several environments; pick one with --env: {}",
                project.name,
                available()
            ),
        },
    }
}

fn select_organization<'s>(session: &'s Session, name: Option<&str>) -> Result<&'s Organization> {
    let organizations = &session.organizations;
    let available = || {
        names(
            organizations
                .iter()
                .map(|org| org.slug.as_deref().unwrap_or(&org.id)),
        )
    };
    match name {
        Some(name) => organizations
            .iter()
            .find(|org| org.id == name || org.slug.as_deref() == Some(name))
            .with_context(|| {
                format!(
                    "you do not belong to an organization `{name}`; yours: {}",
                    available()
                )
            }),
        None => match organizations.as_slice() {
            [organization] => Ok(organization),
            [] => bail!(
                "you do not belong to an organization; create one with `baml cloud orgs create`"
            ),
            _ => bail!(
                "you belong to several organizations; pick one with --org: {}",
                available()
            ),
        },
    }
}

fn select_project<'s>(organization: &'s Organization, name: Option<&str>) -> Result<&'s Project> {
    let available = || names(organization.projects.iter().map(|p| p.name.as_str()));
    match name {
        Some(name) => organization
            .projects
            .iter()
            .find(|project| project.id == name || project.name == name)
            .with_context(|| {
                format!(
                    "organization `{}` has no project `{name}`; it has: {}",
                    organization.name,
                    available()
                )
            }),
        None => match organization.projects.as_slice() {
            [project] => Ok(project),
            [] => bail!(
                "organization `{}` has no projects; create one with `baml cloud projects create`",
                organization.name
            ),
            _ => bail!(
                "organization `{}` has several projects; pick one with --project: {}",
                organization.name,
                available()
            ),
        },
    }
}

fn names<'n>(names: impl Iterator<Item = &'n str>) -> String {
    let names: Vec<&str> = names.collect();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// A cloud command: it gets the connection instead of the dispatcher's context.
pub(crate) trait CloudCommand {
    type Output: Report;
    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>>;
}

struct Scoped<'a, C> {
    command: &'a C,
    scope: &'a CloudScope,
}

impl<C: CloudCommand> Command for Scoped<'_, C> {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = C::Output;

    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<C::Output>> {
        self.command.run(&Cloud::connect(cx, self.scope)?)
    }
}

/// Runs one cloud command, wording a Boundary failure for the user.
pub(crate) fn run<C: CloudCommand>(
    command: &C,
    cx: &CommandContext,
    scope: &CloudScope,
) -> Result<ExitCode> {
    use bcs_api::diagnostics::{Context, CredentialSource, Operation, Outcome as Failure};
    run_command(&Scoped { command, scope }, cx).map_err(|error| {
        match error.downcast::<bcs_api::Error>() {
            Ok(source) => Context {
                endpoint: crate::cloud_config::login_endpoint(cx.project_dir.as_deref()).ok(),
                source: CredentialSource::SavedLogin,
                operation: Operation::Management,
            }
            .report(source, Failure::CloudCommandFailed)
            .into(),
            Err(error) => error,
        }
    })
}

/// One row of a [`Listing`].
pub(crate) trait Row: Serialize {
    const COLUMNS: &'static [Column];
    /// What the rows are, for an empty listing: `organizations`.
    const PLURAL: &'static str;
    fn cells(&self, style: &Style) -> Vec<String>;
}

/// Resources of one kind: a table as text, Boundary's own JSON otherwise.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct Listing<T>(pub Vec<T>);

impl<T: Row> Report for Listing<T> {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        if self.0.is_empty() {
            return layout::hint(out, style, &format!("No {}.", T::PLURAL));
        }
        let rows = self.0.iter().map(|row| row.cells(style)).collect();
        Table::new(T::COLUMNS, rows).write(out, style)
    }
}

/// A resource a [`Detail`] shows.
pub(crate) trait Item: Serialize {
    /// What the resource is called, shown above its fields.
    fn heading(&self) -> String;
    fn fields(&self, style: &Style) -> Vec<(&'static str, String)>;
}

/// One resource: its name, then its labeled values, as text; Boundary's own
/// JSON otherwise.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct Detail<T>(pub T);

impl<T: Item> Report for Detail<T> {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let fields = self
            .0
            .fields(style)
            .into_iter()
            .map(|(label, value)| (label.into(), value))
            .collect();
        Fields::new(fields)
            .heading(style.accent(self.0.heading()))
            .write(out, style)
    }
}

/// A resource and its Studio page: the URL follows its fields as text, and is
/// a `url` key beside Boundary's own JSON. Without a Studio, it is the resource
/// alone.
#[derive(Debug, Serialize)]
pub(crate) struct Linked<T> {
    #[serde(flatten)]
    pub resource: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl<T: Item> Item for Linked<T> {
    fn heading(&self) -> String {
        self.resource.heading()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        let mut fields = self.resource.fields(style);
        if let Some(url) = &self.url {
            fields.push(("URL", style.url(url)));
        }
        fields
    }
}

/// How Boundary spells an enum value, such as `admin` for a role.
pub(crate) fn word(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(other) => other.to_string(),
        Err(_) => "?".to_owned(),
    }
}

/// An ID: secondary to the name beside it.
pub(crate) fn id(style: &Style, id: &str) -> String {
    style.dim(id)
}

/// A value Boundary may leave out, dim `-` when it does.
pub(crate) fn optional(style: &Style, value: Option<&str>) -> String {
    value.map_or_else(|| style.dim("-"), str::to_owned)
}

pub(crate) fn readiness(style: &Style, readiness: Readiness) -> String {
    match readiness {
        Readiness::Ready => style.good(word(&readiness)),
        Readiness::Unavailable => style.bad(word(&readiness)),
        Readiness::Unplaced | Readiness::Provisioning => word(&readiness),
    }
}

/// A time in seconds since the Unix epoch, as RFC 3339.
pub(crate) fn time(unix_seconds: u64) -> String {
    i64::try_from(unix_seconds)
        .ok()
        .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
        .map_or_else(|| unix_seconds.to_string(), |time| time.to_string())
}

/// A time in milliseconds since the Unix epoch, as RFC 3339 to the second.
pub(crate) fn time_ms(unix_ms: i64) -> String {
    jiff::Timestamp::from_millisecond(unix_ms).map_or_else(
        |_| unix_ms.to_string(),
        |time| time.round(jiff::Unit::Second).unwrap_or(time).to_string(),
    )
}

/// A byte count in decimal units: `1.0 GB`.
pub(crate) fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if count < 1000 {
        return format!("{count} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "one decimal is shown")]
    let mut value = count as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(org: Option<&str>, project: Option<&str>) -> CloudScope {
        CloudScope {
            org: org.map(str::to_owned),
            project: project.map(str::to_owned),
            env: None,
        }
    }

    fn resolved(
        org: Option<&str>,
        project: Option<&str>,
        default: Option<&str>,
    ) -> Result<(String, Option<String>)> {
        let session = session();
        let selection = scope(org, project).selection(default);
        let (organization, project) = resolve(&session, &selection)?;
        Ok((organization.id.clone(), project.map(str::to_owned)))
    }

    #[test]
    fn flags_override_the_default_project_piecewise() {
        for (org, project, default, expected) in [
            (None, None, Some("acme/app"), ("org_1", Some("app"))),
            (Some("acme"), None, Some("acme/app"), ("org_1", Some("app"))),
            // An ID and a handle for one organization agree.
            (
                Some("org_1"),
                None,
                Some("acme/app"),
                ("org_1", Some("app")),
            ),
            // Another organization does not inherit the default's project.
            (Some("delta"), None, Some("acme/app"), ("org_3", None)),
            (None, Some("web"), Some("acme/app"), ("org_1", Some("web"))),
            (
                None,
                Some("delta/web"),
                Some("acme/app"),
                ("org_3", Some("web")),
            ),
            (
                Some("delta"),
                Some("web"),
                Some("acme/app"),
                ("org_3", Some("web")),
            ),
            (
                Some("delta"),
                Some("delta/web"),
                None,
                ("org_3", Some("web")),
            ),
            (
                Some("org_3"),
                Some("delta/web"),
                None,
                ("org_3", Some("web")),
            ),
        ] {
            let (org_id, project_name) = expected;
            assert_eq!(
                resolved(org, project, default).unwrap(),
                (org_id.to_owned(), project_name.map(str::to_owned)),
                "--org {org:?} --project {project:?} with default {default:?}"
            );
        }
    }

    #[test]
    fn org_and_qualified_project_must_agree() {
        assert_eq!(
            resolved(Some("acme"), Some("delta/web"), None)
                .unwrap_err()
                .to_string(),
            "--org acme and --project delta/web name different organizations"
        );
    }

    #[test]
    fn a_query_takes_the_default_project_only_inside_the_org_flag() {
        let default = || Some("acme/app".to_owned());
        assert_eq!(
            scope(None, None)
                .query_project(default())
                .unwrap()
                .as_deref(),
            Some("acme/app")
        );
        assert_eq!(
            scope(Some("acme"), None)
                .query_project(default())
                .unwrap()
                .as_deref(),
            Some("acme/app")
        );
        assert_eq!(
            scope(Some("acme"), Some("web"))
                .query_project(default())
                .unwrap()
                .as_deref(),
            Some("acme/web")
        );
        assert_eq!(
            scope(Some("beta"), None)
                .query_project(default())
                .unwrap_err()
                .to_string(),
            "the default project acme/app is not in --org beta; pick one with --project"
        );
        assert_eq!(
            scope(Some("beta"), None)
                .query_project(None)
                .unwrap_err()
                .to_string(),
            "pick a project in --org beta with --project"
        );
        assert_eq!(scope(None, None).query_project(None).unwrap(), None);
        assert_eq!(
            scope(Some("beta"), Some("acme/web"))
                .query_project(default())
                .unwrap_err()
                .to_string(),
            "--org beta and --project acme/web name different organizations"
        );
        assert_eq!(
            scope(Some("acme"), Some("acme/web"))
                .query_project(None)
                .unwrap()
                .as_deref(),
            Some("acme/web")
        );
    }

    #[test]
    fn qualified_project_joins_the_org_flag() {
        let qualified = |org, project| scope(org, project).qualified_project();
        assert_eq!(
            qualified(Some("acme"), Some("app")).unwrap().as_deref(),
            Some("acme/app")
        );
        assert_eq!(
            qualified(Some("acme"), Some("acme/app"))
                .unwrap()
                .as_deref(),
            Some("acme/app")
        );
        assert_eq!(
            qualified(None, Some("app")).unwrap().as_deref(),
            Some("app")
        );
        assert_eq!(qualified(Some("acme"), None).unwrap(), None);
    }

    fn session() -> Session {
        serde_json::from_value(serde_json::json!({
            "user": {"id": "user_1", "email": "a@example.test"},
            "customerHosting": false,
            "organizations": [
                {"id": "org_1", "name": "Acme", "slug": "acme", "role": "admin", "projects": [
                    {"id": "proj_1", "name": "app", "environments": []},
                    {"id": "proj_2", "name": "web", "environments": []},
                ]},
                {"id": "org_2", "name": "Beta", "slug": null, "role": "member", "projects": [
                    {"id": "proj_3", "name": "only", "environments": []},
                ]},
                {"id": "org_3", "name": "Delta", "slug": "delta", "role": "member", "projects": [
                    {"id": "proj_4", "name": "web", "environments": []},
                ]},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn organizations_and_projects_resolve_by_name_or_id() {
        let session = session();
        let acme = select_organization(&session, Some("acme")).unwrap();
        assert_eq!(acme.id, "org_1");
        assert_eq!(
            select_organization(&session, Some("org_2")).unwrap().name,
            "Beta"
        );
        assert_eq!(select_project(acme, Some("web")).unwrap().id, "proj_2");
        assert_eq!(select_project(acme, Some("proj_1")).unwrap().name, "app");
    }

    #[test]
    fn an_unnamed_selection_must_be_the_only_candidate() {
        let session = session();
        assert_eq!(
            select_organization(&session, None).unwrap_err().to_string(),
            "you belong to several organizations; pick one with --org: acme, org_2, delta"
        );
        assert_eq!(
            select_organization(&session, Some("gamma"))
                .unwrap_err()
                .to_string(),
            "you do not belong to an organization `gamma`; yours: acme, org_2, delta"
        );
        let [acme, beta, _] = session.organizations.as_slice() else {
            panic!("three organizations");
        };
        assert_eq!(
            select_project(acme, None).unwrap_err().to_string(),
            "organization `Acme` has several projects; pick one with --project: app, web"
        );
        assert_eq!(select_project(beta, None).unwrap().name, "only");

        let app = select_project(acme, Some("app")).unwrap();
        assert_eq!(
            select_environment(app, None).unwrap_err().to_string(),
            "project `app` has no environments; create one with `baml cloud envs create`"
        );
        assert_eq!(
            select_environment(app, Some("staging"))
                .unwrap_err()
                .to_string(),
            "project `app` has no environment `staging`; it has: none"
        );
    }

    #[test]
    fn a_named_target_takes_the_place_of_its_flag() {
        let flags = CloudScope {
            org: Some("acme".to_owned()),
            project: Some("app".to_owned()),
            env: Some("production".to_owned()),
        };
        assert_eq!(flags.with_org(Some("beta")).org.as_deref(), Some("beta"));
        assert_eq!(flags.with_org(None).org.as_deref(), Some("acme"));
        assert_eq!(
            flags.with_project(Some("beta/web")).project.as_deref(),
            Some("beta/web")
        );
        assert_eq!(
            flags.with_env(Some("staging")).env.as_deref(),
            Some("staging")
        );
        assert_eq!(flags.with_env(None).env.as_deref(), Some("production"));
    }

    #[test]
    fn byte_counts_use_decimal_units_to_one_place() {
        for (count, expected) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (37_822, "37.8 kB"),
            (999_999, "1.0 MB"),
            (1_000_000_000, "1.0 GB"),
            (u64::MAX, "18446.7 PB"),
        ] {
            assert_eq!(bytes(count), expected, "{count}");
        }
    }

    #[test]
    fn millisecond_times_round_to_the_second() {
        assert_eq!(time_ms(1_794_359_560_117), "2026-11-11T01:12:40Z");
        assert_eq!(time_ms(i64::MAX), i64::MAX.to_string());
    }
}
