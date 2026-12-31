use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

/// The `[boundary]` settings of the project a command runs in.
#[derive(Default, Deserialize)]
pub(crate) struct Boundary {
    project: Option<String>,
    api_url: Option<String>,
    /// Whether the command runs in a project at all.
    #[serde(skip)]
    pub in_project: bool,
}

impl Boundary {
    /// The settings of the project at `project_dir`, or around the current
    /// directory. Defaults outside any project.
    pub fn discover(project_dir: Option<&Path>) -> Result<Self> {
        match crate::project_load::find_project_root_from(project_dir)? {
            Some(root) => Ok(Self {
                in_project: true,
                ..Self::read(&root)?
            }),
            None => Ok(Self::default()),
        }
    }

    fn read(root: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(root.join("baml.toml")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).context("Could not read Boundary project configuration");
            }
        };
        let mut manifest: toml::Table = toml::from_str(&text).context("Invalid baml.toml")?;
        match manifest.remove("boundary") {
            Some(settings) => settings.try_into().context("Invalid [boundary] settings"),
            None => Ok(Self::default()),
        }
    }

    pub fn endpoint(&self) -> bcs_api::error::Result<bcs_api::Endpoint> {
        bcs_api::endpoint(self.api_url.as_deref())
    }

    /// The project to use when no flag names one, and where it is set.
    pub fn default_project(&self) -> Result<Option<(String, &'static str)>, baml_env::EnvError> {
        Ok(match baml_env::string_var("BOUNDARY_PROJECT")? {
            Some(project) => Some((project, "BOUNDARY_PROJECT")),
            None => self.project.clone().map(|project| (project, "baml.toml")),
        })
    }
}

pub(crate) fn login_endpoint(project_dir: Option<&Path>) -> Result<bcs_api::Endpoint> {
    Ok(Boundary::discover(project_dir)?.endpoint()?)
}
