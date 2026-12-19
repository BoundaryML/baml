use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use bcs_api::cloud::{
    Page,
    dashboards::{Dashboard, DashboardVersion, NewDashboard},
};
use clap::{Args, Subcommand};

use super::{
    Cloud, CloudCommand, CloudScope, Detail, Item, Linked, Listing, Row, bytes, id, time_ms,
};
use crate::{
    ExitCode,
    output::{CommandContext, Outcome, Style, layout::Column},
    reporter::Reporter,
};

#[derive(Subcommand, Debug)]
pub(crate) enum DashboardsCommands {
    #[command(
        after_long_help = "Examples:\n  List the dashboards of the selected project:\n    baml cloud dashboards list\n\n  List another project's:\n    baml cloud dashboards list --project acme/app"
    )]
    List(DashboardsListArgs),
    #[command(
        after_long_help = "Examples:\n  Show a dashboard by the ID `baml cloud dashboards list` shows:\n    baml cloud dashboards get dsh_123"
    )]
    Get(DashboardsGetArgs),
    #[command(
        after_long_help = "Examples:\n  Create a dashboard that queries your personal environment:\n    baml cloud dashboards create latency.html --key latency --name \"Latency\"\n\n  Create one that queries production:\n    baml cloud dashboards create latency.html --key latency --env production"
    )]
    Create(DashboardsCreateArgs),
    #[command(
        after_long_help = "Examples:\n  Rename a dashboard:\n    baml cloud dashboards update dsh_123 --name \"Latency by model\"\n\n  Save a new version:\n    baml cloud dashboards update dsh_123 --file latency.html"
    )]
    Update(DashboardsUpdateArgs),
    #[command(
        after_long_help = "Examples:\n  Delete a dashboard:\n    baml cloud dashboards delete dsh_123"
    )]
    Delete(DashboardsDeleteArgs),
    #[command(
        after_long_help = "Examples:\n  List a dashboard's versions:\n    baml cloud dashboards history dsh_123"
    )]
    History(DashboardsHistoryArgs),
}

impl DashboardsCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::List(args) => super::run(args, cx, scope),
            Self::Get(args) => super::run(args, cx, scope),
            Self::Create(args) => super::run(args, cx, scope),
            Self::Update(args) => super::run(args, cx, scope),
            Self::Delete(args) => super::run(args, cx, scope),
            Self::History(args) => super::run(args, cx, scope),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsListArgs {}

#[derive(Args, Debug)]
pub(crate) struct DashboardsGetArgs {
    pub id: String,
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsCreateArgs {
    pub file: PathBuf,

    #[arg(long, value_name = "KEY")]
    pub key: String,

    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsUpdateArgs {
    pub id: String,

    #[arg(long, value_name = "NAME", required_unless_present = "file")]
    pub name: Option<String>,

    #[arg(long, value_name = "PATH")]
    pub file: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsDeleteArgs {
    pub id: String,
}

#[derive(Args, Debug)]
pub(crate) struct DashboardsHistoryArgs {
    pub id: String,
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

fn saved(created_at: u64) -> String {
    time_ms(i64::try_from(created_at).unwrap_or(i64::MAX))
}

fn read_html(path: &std::path::Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("could not read {}", path.display()))
}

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

impl CloudCommand for DashboardsListArgs {
    type Output = Listing<Dashboard>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let project = &cloud.project()?.id;
        let mut dashboards = Vec::new();
        let mut page = Page::default();
        loop {
            let list = cloud.client.list_dashboards(project, &page)?;
            dashboards.extend(list.dashboards);
            match list.next_cursor {
                Some(cursor) => page.cursor = Some(cursor),
                None => return Ok(Outcome::ok(Listing(dashboards))),
            }
        }
    }
}

impl CloudCommand for DashboardsGetArgs {
    type Output = Detail<Dashboard>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        Ok(Outcome::ok(Detail(current(cloud, &self.id)?)))
    }
}

impl CloudCommand for DashboardsCreateArgs {
    type Output = Detail<Linked<Dashboard>>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let html = read_html(&self.file)?;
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
                key: &self.key,
                name: self.name.as_deref().unwrap_or(&self.key),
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
        Ok(Outcome::ok(Detail(Linked {
            resource: dashboard,
            url,
        })))
    }
}

impl CloudCommand for DashboardsUpdateArgs {
    type Output = Detail<Dashboard>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let html = self.file.as_deref().map(read_html).transpose()?;
        let latest = current(cloud, &self.id)?.latest;
        let name = self.name.as_deref().unwrap_or(&latest.name);
        let dashboard = match html {
            Some(html) => cloud
                .client
                .save_dashboard(&self.id, name, latest.version, &html)?,
            None => cloud
                .client
                .rename_dashboard(&self.id, name, latest.version)?,
        };
        Ok(Outcome::ok(Detail(dashboard)))
    }
}

impl CloudCommand for DashboardsDeleteArgs {
    type Output = ();

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<()>> {
        current(cloud, &self.id)?;
        cloud.client.delete_dashboard(&self.id)?;
        Reporter::new().status("Deleted", format!("dashboard {}", self.id));
        Ok(Outcome::ok(()))
    }
}

impl CloudCommand for DashboardsHistoryArgs {
    type Output = Listing<DashboardVersion>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        current(cloud, &self.id)?;
        let mut versions = Vec::new();
        let mut page = Page::default();
        loop {
            let history = cloud.client.dashboard_history(&self.id, &page)?;
            versions.extend(history.versions);
            match history.next_cursor {
                Some(cursor) => page.cursor = Some(cursor),
                None => return Ok(Outcome::ok(Listing(versions))),
            }
        }
    }
}
