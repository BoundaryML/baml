//! `baml cloud org`, `baml cloud project` and `baml cloud env`.

use anyhow::Result;
use bcs_api::cloud::{
    hosting::{EnvironmentHosting, PlacementChoice},
    organizations::{
        Environment, NewEnvironment, NewEnvironmentKind, NewOrganization, Organization, Project,
    },
};
use clap::{Args, Subcommand, ValueEnum};

use super::{
    Cloud, CloudCommand, CloudScope, Detail, Item, Listing, Row, id, names, optional, readiness,
    word,
};
use crate::{
    ExitCode,
    output::{CommandContext, Outcome, Style, layout::Column},
};

#[derive(Subcommand, Debug)]
pub(crate) enum OrgCommands {
    /// List the organizations you belong to.
    #[command(after_long_help = "Examples:\n  List your organizations:\n    baml cloud orgs list")]
    List(OrgListArgs),
    /// Show one organization and its projects.
    #[command(
        after_long_help = "Examples:\n  Show an organization:\n    baml cloud orgs get acme\n\n  Show the only one you belong to:\n    baml cloud orgs get"
    )]
    Get(OrgGetArgs),
    /// Create an organization.
    #[command(
        after_long_help = "Examples:\n  Create an organization:\n    baml cloud orgs create \"Acme Inc\" --handle acme"
    )]
    Create(OrgCreateArgs),
}

impl OrgCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::List(args) => super::run(args, cx, scope),
            Self::Get(args) => super::run(args, cx, &scope.with_org(args.org.as_deref())),
            Self::Create(args) => super::run(args, cx, scope),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct OrgListArgs {}

#[derive(Args, Debug)]
pub(crate) struct OrgGetArgs {
    /// The organization, by handle or ID. Defaults to `--org`, then the only one you belong to.
    #[arg(id = "named_org", value_name = "ORG", conflicts_with = "org")]
    pub org: Option<String>,
}

#[derive(Args, Debug)]
pub(crate) struct OrgCreateArgs {
    /// The organization's display name.
    pub name: String,

    /// The handle that names the organization in `org_handle/project_name`.
    #[arg(long, value_name = "HANDLE")]
    pub handle: String,

    /// Let anyone with an email address at your domain join.
    #[arg(long)]
    pub allow_email_domain_joining: bool,
}

impl Row for Organization {
    const COLUMNS: &'static [Column] = &[
        Column::text("HANDLE"),
        Column::text("NAME"),
        Column::text("ROLE"),
        Column::number("PROJECTS"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "organizations";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            optional(style, self.slug.as_deref()),
            self.name.clone(),
            word(&self.role),
            self.projects.len().to_string(),
            id(style, &self.id),
        ]
    }
}

impl Item for Organization {
    fn heading(&self) -> String {
        self.name.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        vec![
            ("Handle", optional(style, self.slug.as_deref())),
            ("Role", word(&self.role)),
            (
                "Projects",
                names(self.projects.iter().map(|project| project.name.as_str())),
            ),
            ("ID", id(style, &self.id)),
        ]
    }
}

impl CloudCommand for OrgListArgs {
    type Output = Listing<Organization>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Listing(cloud.session()?.organizations.clone())))
    }
}

impl CloudCommand for OrgGetArgs {
    type Output = Detail<Organization>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Detail(cloud.organization()?.clone())))
    }
}

impl CloudCommand for OrgCreateArgs {
    type Output = Detail<Organization>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let organization = cloud.client.create_organization(&NewOrganization {
            name: self.name.clone(),
            slug: self.handle.clone(),
            allow_email_domain_joining: self.allow_email_domain_joining,
        })?;
        Ok(Outcome::ok(Detail(organization)))
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum ProjectCommands {
    /// List the organization's projects.
    #[command(
        after_long_help = "Examples:\n  List the projects of the selected organization:\n    baml cloud projects list\n\n  List another organization's:\n    baml cloud projects list --org acme"
    )]
    List(ProjectListArgs),
    /// Show one project and its environments.
    #[command(
        after_long_help = "Examples:\n  Show a project:\n    baml cloud projects get acme/app\n\n  Show the selected project:\n    baml cloud projects get"
    )]
    Get(ProjectGetArgs),
    /// Create a project in the organization.
    #[command(
        after_long_help = "Examples:\n  Create a project:\n    baml cloud projects create app --org acme"
    )]
    Create(ProjectCreateArgs),
}

impl ProjectCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::List(args) => super::run(args, cx, scope),
            Self::Get(args) => super::run(args, cx, &scope.with_project(args.project.as_deref())),
            Self::Create(args) => super::run(args, cx, scope),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct ProjectListArgs {}

#[derive(Args, Debug)]
pub(crate) struct ProjectGetArgs {
    /// The project, by name or ID; `org_handle/project_name` also picks the organization.
    /// Defaults to `--project`, then `BOUNDARY_PROJECT`, then the only one.
    #[arg(
        id = "named_project",
        value_name = "PROJECT",
        conflicts_with = "project"
    )]
    pub project: Option<String>,
}

#[derive(Args, Debug)]
pub(crate) struct ProjectCreateArgs {
    /// The project's name, the second half of `org_handle/project_name`.
    pub name: String,
}

impl Row for Project {
    const COLUMNS: &'static [Column] = &[
        Column::text("NAME"),
        Column::text("ENVIRONMENTS"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "projects";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.name.clone(),
            names(self.environments.iter().map(|e| e.name.as_str())),
            id(style, &self.id),
        ]
    }
}

impl Item for Project {
    fn heading(&self) -> String {
        self.name.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        vec![
            (
                "Environments",
                names(self.environments.iter().map(|e| e.name.as_str())),
            ),
            ("ID", id(style, &self.id)),
        ]
    }
}

impl CloudCommand for ProjectListArgs {
    type Output = Listing<Project>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Listing(cloud.organization()?.projects.clone())))
    }
}

impl CloudCommand for ProjectGetArgs {
    type Output = Detail<Project>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Detail(cloud.project()?.clone())))
    }
}

impl CloudCommand for ProjectCreateArgs {
    type Output = Detail<Project>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let project = cloud
            .client
            .create_project(&cloud.organization()?.id, &self.name)?;
        Ok(Outcome::ok(Detail(project)))
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum EnvCommands {
    /// List the project's environments.
    #[command(
        after_long_help = "Examples:\n  List the environments of the selected project:\n    baml cloud envs list\n\n  List another project's:\n    baml cloud envs list --project acme/app"
    )]
    List(EnvListArgs),
    /// Show one environment.
    #[command(
        after_long_help = "Examples:\n  Show an environment:\n    baml cloud envs get staging\n\n  Show another project's:\n    baml cloud envs get production --project acme/app"
    )]
    Get(EnvGetArgs),
    /// Create an environment in the project.
    #[command(
        after_long_help = "Examples:\n  Create a custom environment:\n    baml cloud envs create preview\n\n  Create the staging environment:\n    baml cloud envs create staging --kind staging"
    )]
    Create(EnvCreateArgs),
    /// Show where an environment's data is hosted.
    #[command(
        after_long_help = "Examples:\n  Show where production is hosted:\n    baml cloud envs hosting production"
    )]
    Hosting(EnvHostingArgs),
}

impl EnvCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::List(args) => super::run(args, cx, scope),
            Self::Get(args) => super::run(args, cx, &scope.with_env(args.env.as_deref())),
            Self::Create(args) => super::run(args, cx, scope),
            Self::Hosting(args) => super::run(args, cx, &scope.with_env(args.env.as_deref())),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct EnvListArgs {}

#[derive(Args, Debug)]
pub(crate) struct EnvGetArgs {
    /// The environment, by name or ID. Defaults to `--env`, then the project's only one.
    #[arg(id = "named_env", value_name = "ENV", conflicts_with = "env")]
    pub env: Option<String>,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default)]
pub(crate) enum EnvKind {
    Production,
    Staging,
    #[default]
    Custom,
}

#[derive(Args, Debug)]
pub(crate) struct EnvCreateArgs {
    /// The environment's name.
    pub name: String,

    /// What the environment is for.
    #[arg(long, value_enum, default_value_t)]
    pub kind: EnvKind,
}

#[derive(Args, Debug)]
pub(crate) struct EnvHostingArgs {
    /// The environment, by name or ID. Defaults to `--env`, then the project's only one.
    #[arg(id = "named_env", value_name = "ENV", conflicts_with = "env")]
    pub env: Option<String>,
}

impl Row for Environment {
    const COLUMNS: &'static [Column] = &[
        Column::text("NAME"),
        Column::text("KIND"),
        Column::text("READINESS"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "environments";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.name.clone(),
            word(&self.kind),
            readiness(style, self.readiness),
            id(style, &self.id),
        ]
    }
}

impl Item for Environment {
    fn heading(&self) -> String {
        self.name.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        let mut fields = vec![
            ("Kind", word(&self.kind)),
            ("Readiness", readiness(style, self.readiness)),
        ];
        if let Some(owner) = &self.personal_owner {
            fields.push(("Owner", owner.name.clone().unwrap_or(owner.id.clone())));
        }
        fields.push(("ID", id(style, &self.id)));
        fields
    }
}

impl Item for EnvironmentHosting {
    fn heading(&self) -> String {
        self.name.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        let mut fields = vec![
            ("Hosting", word(&self.hosting)),
            ("Readiness", readiness(style, self.readiness)),
        ];
        if let Some(plane) = &self.data_plane {
            fields.push((
                "Data plane",
                format!("{} {}", plane.name, id(style, &plane.id)),
            ));
            if let Some(url) = &plane.url {
                fields.push(("Data plane URL", style.url(url)));
            }
        }
        fields.push(("ID", id(style, &self.environment_id)));
        fields
    }
}

impl CloudCommand for EnvListArgs {
    type Output = Listing<Environment>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Listing(cloud.project()?.environments.clone())))
    }
}

impl CloudCommand for EnvGetArgs {
    type Output = Detail<Environment>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Detail(cloud.selected_environment()?.clone())))
    }
}

impl CloudCommand for EnvCreateArgs {
    type Output = Detail<Environment>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let environment = cloud.client.create_environment(
            &cloud.project()?.id,
            &NewEnvironment {
                name: self.name.clone(),
                kind: match self.kind {
                    EnvKind::Production => NewEnvironmentKind::Production,
                    EnvKind::Staging => NewEnvironmentKind::Staging,
                    EnvKind::Custom => NewEnvironmentKind::Custom,
                },
                placement: PlacementChoice::Default,
            },
        )?;
        Ok(Outcome::ok(Detail(environment)))
    }
}

impl CloudCommand for EnvHostingArgs {
    type Output = Detail<EnvironmentHosting>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let environment = cloud.selected_environment()?;
        Ok(Outcome::ok(Detail(
            cloud.client.environment_hosting(&environment.id)?,
        )))
    }
}
