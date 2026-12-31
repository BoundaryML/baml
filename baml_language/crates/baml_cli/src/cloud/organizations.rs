//! `baml cloud org`, `baml cloud project` and `baml cloud env`.

use anyhow::Result;
use bcs_api::cloud::{
    hosting::{EnvironmentHosting, PlacementChoice},
    organizations::{
        Environment, NewEnvironment, NewEnvironmentKind, NewOrganization, Organization, Project,
    },
};
use clap::{Subcommand, ValueEnum};

use super::{CloudScope, Detail, Item, Listing, Row, id, names, optional, readiness, word};
use crate::{
    ExitCode,
    output::{CommandContext, Style, layout::Column},
};

#[derive(Subcommand, Debug)]
pub(crate) enum OrgCommands {
    /// List the organizations you belong to.
    #[command(after_long_help = "Examples:\n  List your organizations:\n    baml cloud orgs list")]
    List,
    /// Show one organization and its projects.
    #[command(
        after_long_help = "Examples:\n  Show an organization:\n    baml cloud orgs get acme\n\n  Show the only one you belong to:\n    baml cloud orgs get"
    )]
    Get {
        /// The organization, by handle or ID. Defaults to `--org`, then the only one you belong to.
        #[arg(id = "named_org", value_name = "ORG", conflicts_with = "org")]
        org: Option<String>,
    },
    /// Create an organization.
    #[command(
        after_long_help = "Examples:\n  Create an organization:\n    baml cloud orgs create \"Acme Inc\" --handle acme"
    )]
    Create {
        /// The organization's display name.
        name: String,

        /// The handle that names the organization in `org_handle/project_name`.
        #[arg(long, value_name = "HANDLE")]
        handle: String,

        /// Let anyone with an email address at your domain join.
        #[arg(long)]
        allow_email_domain_joining: bool,
    },
}

impl OrgCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        let scope = match self {
            Self::Get { org } => &scope.with_org(org.as_deref()),
            _ => scope,
        };
        super::run(cx, scope, |cloud| match self {
            Self::List => cloud.show(&Listing(&cloud.session()?.organizations)),
            Self::Get { .. } => cloud.show(&Detail(cloud.organization()?)),
            Self::Create {
                name,
                handle,
                allow_email_domain_joining,
            } => {
                let organization = cloud.client.create_organization(&NewOrganization {
                    name: name.clone(),
                    slug: handle.clone(),
                    allow_email_domain_joining: *allow_email_domain_joining,
                })?;
                cloud.show(&Detail(&organization))
            }
        })
    }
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

#[derive(Subcommand, Debug)]
pub(crate) enum ProjectCommands {
    /// List the organization's projects.
    #[command(
        after_long_help = "Examples:\n  List the projects of the selected organization:\n    baml cloud projects list\n\n  List another organization's:\n    baml cloud projects list --org acme"
    )]
    List,
    /// Show one project and its environments.
    #[command(
        after_long_help = "Examples:\n  Show a project:\n    baml cloud projects get acme/app\n\n  Show the selected project:\n    baml cloud projects get"
    )]
    Get {
        /// The project, by name or ID; `org_handle/project_name` also picks the organization.
        /// Defaults to `--project`, then `BOUNDARY_PROJECT`, then the only one.
        #[arg(
            id = "named_project",
            value_name = "PROJECT",
            conflicts_with = "project"
        )]
        project: Option<String>,
    },
    /// Create a project in the organization.
    #[command(
        after_long_help = "Examples:\n  Create a project:\n    baml cloud projects create app --org acme"
    )]
    Create {
        /// The project's name, the second half of `org_handle/project_name`.
        name: String,
    },
}

impl ProjectCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        let scope = match self {
            Self::Get { project } => &scope.with_project(project.as_deref()),
            _ => scope,
        };
        super::run(cx, scope, |cloud| match self {
            Self::List => cloud.show(&Listing(&cloud.organization()?.projects)),
            Self::Get { .. } => cloud.show(&Detail(cloud.project()?)),
            Self::Create { name } => {
                let organization = &cloud.organization()?.id;
                cloud.show(&Detail(&cloud.client.create_project(organization, name)?))
            }
        })
    }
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

#[derive(Subcommand, Debug)]
pub(crate) enum EnvCommands {
    /// List the project's environments.
    #[command(
        after_long_help = "Examples:\n  List the environments of the selected project:\n    baml cloud envs list\n\n  List another project's:\n    baml cloud envs list --project acme/app"
    )]
    List,
    /// Show one environment.
    #[command(
        after_long_help = "Examples:\n  Show an environment:\n    baml cloud envs get staging\n\n  Show another project's:\n    baml cloud envs get production --project acme/app"
    )]
    Get {
        /// The environment, by name or ID. Defaults to `--env`, then the project's only one.
        #[arg(id = "named_env", value_name = "ENV", conflicts_with = "env")]
        env: Option<String>,
    },
    /// Create an environment in the project.
    #[command(
        after_long_help = "Examples:\n  Create a custom environment:\n    baml cloud envs create preview\n\n  Create the staging environment:\n    baml cloud envs create staging --kind staging"
    )]
    Create {
        /// The environment's name.
        name: String,

        /// What the environment is for.
        #[arg(long, value_enum, default_value_t)]
        kind: EnvKind,
    },
    /// Show where an environment's data is hosted.
    #[command(
        after_long_help = "Examples:\n  Show where production is hosted:\n    baml cloud envs hosting production"
    )]
    Hosting {
        /// The environment, by name or ID. Defaults to `--env`, then the project's only one.
        #[arg(id = "named_env", value_name = "ENV", conflicts_with = "env")]
        env: Option<String>,
    },
}

impl EnvCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        let scope = match self {
            Self::Get { env } | Self::Hosting { env } => &scope.with_env(env.as_deref()),
            _ => scope,
        };
        super::run(cx, scope, |cloud| match self {
            Self::List => cloud.show(&Listing(&cloud.project()?.environments)),
            Self::Get { .. } => cloud.show(&Detail(cloud.selected_environment()?)),
            Self::Create { name, kind } => {
                let environment = cloud.client.create_environment(
                    &cloud.project()?.id,
                    &NewEnvironment {
                        name: name.clone(),
                        kind: match kind {
                            EnvKind::Production => NewEnvironmentKind::Production,
                            EnvKind::Staging => NewEnvironmentKind::Staging,
                            EnvKind::Custom => NewEnvironmentKind::Custom,
                        },
                        placement: PlacementChoice::Default,
                    },
                )?;
                cloud.show(&Detail(&environment))
            }
            Self::Hosting { .. } => {
                let environment = cloud.selected_environment()?;
                cloud.show(&Detail(&cloud.client.environment_hosting(&environment.id)?))
            }
        })
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, Default)]
pub(crate) enum EnvKind {
    Production,
    Staging,
    #[default]
    Custom,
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
