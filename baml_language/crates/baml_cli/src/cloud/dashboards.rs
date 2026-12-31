//! `baml cloud dashboards`: a project's dashboards. A dashboard is one HTML
//! file; every save is a new version.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use bcs_api::cloud::{
    Page,
    dashboards::{Dashboard, DashboardVersion, NewDashboard},
};
use clap::{Args, Subcommand};

use super::{Cloud, CloudScope, Detail, Item, Linked, Listing, Row, bytes, id, time_ms};
use crate::{
    ExitCode,
    output::{CommandContext, Style, layout::Column},
    reporter::Reporter,
};

#[derive(Subcommand, Debug)]
pub(crate) enum DashboardsCommands {
    /// List the project's dashboards.
    #[command(
        after_long_help = "Examples:\n  List the dashboards of the selected project:\n    baml cloud dashboards list\n\n  List another project's:\n    baml cloud dashboards list --project acme/app"
    )]
    List,
    /// Show one dashboard.
    #[command(
        after_long_help = "Examples:\n  Show a dashboard by the ID `baml cloud dashboards list` shows:\n    baml cloud dashboards get dsh_123"
    )]
    Get {
        /// The dashboard's ID.
        id: String,
    },
    /// Create a dashboard from an HTML file.
    #[command(
        after_long_help = "Examples:\n  Create a dashboard that queries your personal environment:\n    baml cloud dashboards create latency.html --key latency --name \"Latency\"\n\n  Create one that queries production:\n    baml cloud dashboards create latency.html --key latency --env production"
    )]
    Create(DashboardsCreateArgs),
    /// Rename a dashboard or save a new version of it.
    #[command(
        after_long_help = "Examples:\n  Rename a dashboard:\n    baml cloud dashboards update dsh_123 --name \"Latency by model\"\n\n  Save a new version:\n    baml cloud dashboards update dsh_123 --file latency.html"
    )]
    Update {
        /// The dashboard's ID.
        id: String,

        /// The dashboard's new display name.
        #[arg(long, value_name = "NAME", required_unless_present = "file")]
        name: Option<String>,

        /// An HTML file to save as the dashboard's next version.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
    },
    /// Delete a dashboard and its versions.
    #[command(
        after_long_help = "Examples:\n  Delete a dashboard:\n    baml cloud dashboards delete dsh_123"
    )]
    Delete {
        /// The dashboard's ID.
        id: String,
    },
    /// List a dashboard's versions, newest first.
    #[command(
        after_long_help = "Examples:\n  List a dashboard's versions:\n    baml cloud dashboards history dsh_123"
    )]
    History {
        /// The dashboard's ID.
        id: String,
    },
}

impl DashboardsCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        super::run(cx, scope, |cloud| match self {
            Self::List => {
                let project = &cloud.project()?.id;
                let dashboards = all_pages(|page| {
                    let list = cloud.client.list_dashboards(project, page)?;
                    Ok((list.dashboards, list.next_cursor))
                })?;
                cloud.show(&Listing(&dashboards))
            }
            Self::Get { id } => cloud.show(&Detail(&current(cloud, id)?)),
            Self::Create(args) => cloud.show(&Detail(&create(cloud, args)?)),
            Self::Update { id, name, file } => {
                let html = file.as_deref().map(read_html).transpose()?;
                let latest = current(cloud, id)?.latest;
                let name = name.as_deref().unwrap_or(&latest.name);
                let dashboard = match html {
                    Some(html) => cloud
                        .client
                        .save_dashboard(id, name, latest.version, &html)?,
                    None => cloud.client.rename_dashboard(id, name, latest.version)?,
                };
                cloud.show(&Detail(&dashboard))
            }
            Self::Delete { id } => {
                current(cloud, id)?;
                cloud.client.delete_dashboard(id)?;
                Reporter::new().status("Deleted", format!("dashboard {id}"));
                Ok(ExitCode::Success)
            }
            Self::History { id } => {
                current(cloud, id)?;
                let versions = all_pages(|page| {
                    let history = cloud.client.dashboard_history(id, page)?;
                    Ok((history.versions, history.next_cursor))
                })?;
                cloud.show(&Listing(&versions))
            }
        })
    }
}

/// Every item of a list Boundary returns in pages, each with the next one's cursor.
fn all_pages<T>(
    fetch: impl Fn(&Page) -> bcs_api::error::Result<(Vec<T>, Option<String>)>,
) -> Result<Vec<T>> {
    let mut items = Vec::new();
    let mut page = Page::default();
    loop {
        let (more, next_cursor) = fetch(&page)?;
        items.extend(more);
        match next_cursor {
            Some(cursor) => page.cursor = Some(cursor),
            None => return Ok(items),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsCreateArgs {
    /// The dashboard's HTML file.
    pub file: PathBuf,

    /// The dashboard's key, unique in the project.
    #[arg(long, value_name = "KEY")]
    pub key: String,

    /// The dashboard's display name; defaults to the key.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

impl Row for Dashboard {
    const COLUMNS: &'static [Column] = &[
        Column::text("KEY"),
        Column::text("NAME"),
        Column::number("VERSION"),
        Column::text("SAVED"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "dashboards";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.key.clone(),
            self.latest.name.clone(),
            self.latest.version.to_string(),
            saved(self.latest.created_at),
            id(style, &self.id),
        ]
    }
}

impl Item for Dashboard {
    fn heading(&self) -> String {
        self.latest.name.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        vec![
            ("Key", self.key.clone()),
            ("Version", self.latest.version.to_string()),
            ("Size", bytes(self.latest.size)),
            ("Saved", saved(self.latest.created_at)),
            ("Saved by", id(style, &self.latest.created_by)),
            ("SHA-256", style.dim(&self.latest.sha256)),
            ("ID", id(style, &self.id)),
        ]
    }
}

impl Row for DashboardVersion {
    const COLUMNS: &'static [Column] = &[
        Column::number("VERSION"),
        Column::text("NAME"),
        Column::number("SIZE"),
        Column::text("SAVED"),
        Column::text("SAVED BY"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "versions";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.version.to_string(),
            self.name.clone(),
            bytes(self.size),
            saved(self.created_at),
            id(style, &self.created_by),
            id(style, &self.id),
        ]
    }
}

/// When a version was saved. The SDK documents `created_at` as Unix seconds,
/// but Boundary sends Unix milliseconds.
fn saved(created_at: u64) -> String {
    time_ms(i64::try_from(created_at).unwrap_or(i64::MAX))
}

fn read_html(path: &std::path::Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("could not read {}", path.display()))
}

/// The dashboard with this ID, as last saved, which must be in what the flags
/// or the default project select. `--env` does not apply: a dashboard records
/// its project but not its environment.
fn current(cloud: &Cloud<'_>, id: &str) -> Result<Dashboard> {
    if cloud.scope.env.is_some() {
        bail!("--env does not apply to a dashboard named by ID");
    }
    let page = Page {
        cursor: None,
        limit: Some(1),
    };
    let dashboard = cloud.client.dashboard_history(id, &page)?.dashboard;
    cloud.require_selected(&dashboard.project_id, &format!("dashboard {id}"))?;
    Ok(dashboard)
}

fn create(cloud: &Cloud<'_>, args: &DashboardsCreateArgs) -> Result<Linked<Dashboard>> {
    let html = read_html(&args.file)?;
    let studio = cloud.studio()?;
    let organization = &cloud.organization()?.id;
    let project = &cloud.project()?.id;
    let environment = match cloud.environment()? {
        Some(environment) => environment.id.clone(),
        None => cloud.client.personal_environment(project)?.id,
    };
    let dashboard = cloud.client.create_dashboard(
        project,
        &NewDashboard {
            key: &args.key,
            name: args.name.as_deref().unwrap_or(&args.key),
            environment: &environment,
        },
        &html,
    )?;
    let url = studio
        .map(|studio| {
            studio.link(&[
                organization,
                "projects",
                project,
                "environments",
                &environment,
                "dashboards",
                &dashboard.key,
            ])
        })
        .transpose()?;
    Ok(Linked {
        resource: dashboard,
        url,
    })
}
