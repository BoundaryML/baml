use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct Boundary {
    pub project: Option<String>,
    pub api_url: Option<String>,
    /// Dashboard management uses the control plane, independently of the login's API endpoint.
    pub control_api_url: Option<String>,
    /// Builds sent to Boundary carry the package's source text (BEP-088).
    #[serde(default = "enabled")]
    pub upload_source: bool,
}

fn enabled() -> bool {
    true
}

impl Default for Boundary {
    fn default() -> Self {
        Self {
            project: None,
            api_url: None,
            control_api_url: None,
            upload_source: true,
        }
    }
}
impl Boundary {
    pub fn read(root: &Path) -> Result<Self> {
        let path = root.join("baml.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).context("Could not read Boundary project configuration");
            }
        };
        let manifest: toml::Value = toml::from_str(&text).context("Invalid baml.toml")?;
        manifest
            .get("boundary")
            .map(|value| {
                value
                    .clone()
                    .try_into()
                    .context("Invalid [boundary] settings")
            })
            .unwrap_or_else(|| Ok(Self::default()))
    }
    pub fn endpoint(&self) -> bcs_api::error::Result<bcs_api::Endpoint> {
        bcs_api::endpoint(self.api_url.as_deref())
    }

    pub fn control_endpoint(&self, api: &bcs_api::Endpoint) -> Result<bcs_api::Endpoint> {
        self.control_endpoint_with(api, baml_env::string_var("BOUNDARY_CONTROL_API_URL")?)
    }

    fn control_endpoint_with(
        &self,
        api: &bcs_api::Endpoint,
        override_url: Option<String>,
    ) -> Result<bcs_api::Endpoint> {
        let selected = override_url.or_else(|| self.control_api_url.clone());
        let selected = match selected {
            Some(selected) => selected,
            None if api.as_str() == bcs_api::DEFAULT_API_URL => {
                "https://services.cloud.boundaryml.com".to_owned()
            }
            None => anyhow::bail!(
                "A custom Boundary API needs BOUNDARY_CONTROL_API_URL or [boundary].control_api_url for dashboard management"
            ),
        };
        Ok(bcs_api::Endpoint::parse(&selected)?)
    }
}

pub(crate) fn login_endpoint(project_dir: Option<&Path>) -> Result<bcs_api::Endpoint> {
    let root = crate::project_load::find_project_root_from(project_dir)?
        .unwrap_or(std::env::current_dir()?);
    Ok(Boundary::read(&root)?.endpoint()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_control_endpoint_defaults_only_for_the_production_api() {
        let settings = Boundary::default();
        let production = bcs_api::Endpoint::parse(bcs_api::DEFAULT_API_URL).unwrap();
        assert_eq!(
            settings
                .control_endpoint_with(&production, None)
                .unwrap()
                .as_str(),
            "https://services.cloud.boundaryml.com"
        );
        let custom = bcs_api::Endpoint::parse("http://localhost:9000").unwrap();
        let error = settings.control_endpoint_with(&custom, None).unwrap_err();
        assert!(error.to_string().contains("BOUNDARY_CONTROL_API_URL"));
    }

    #[test]
    fn dashboard_control_endpoint_override_wins_and_validates_transport() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("baml.toml"), "[boundary]\napi_url = 'http://localhost:9000'\ncontrol_api_url = 'http://localhost:9001'\n").unwrap();
        let settings = Boundary::read(root.path()).unwrap();
        let api = bcs_api::Endpoint::parse(settings.api_url.as_ref().unwrap()).unwrap();
        assert_eq!(
            settings.control_endpoint_with(&api, None).unwrap().as_str(),
            "http://localhost:9001"
        );
        assert_eq!(
            settings
                .control_endpoint_with(&api, Some("https://control.example.test".into()))
                .unwrap()
                .as_str(),
            "https://control.example.test"
        );
        for url in [
            "http://control.example.test",
            "https://secret@control.example.test",
            "https://control.example.test?token=secret",
            "https://control.example.test#secret",
        ] {
            let error = settings
                .control_endpoint_with(&api, Some(url.into()))
                .unwrap_err();
            assert!(!format!("{error:?} {error}").contains("secret"));
        }
    }
}
