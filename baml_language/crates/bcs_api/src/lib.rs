pub use bcs_sdk::{ApiErrorBody, HttpFailure, credentials, response, telemetry, upload};
#[cfg(feature = "auth")]
pub use bcs_sdk::{
    Caller, Client, DEFAULT_API_URL, DeviceLogin, Endpoint, Error, LoginPoll, Secret, Session,
    Store, StoredSession, api_keys, auth, error, query,
};
#[cfg(feature = "cloud")]
pub use bcs_sdk::{CloudClient, cloud};

#[cfg(feature = "auth")]
pub mod diagnostics;

#[cfg(feature = "cloud")]
pub const DEFAULT_SERVICES_URL: &str = "https://services.cloud.boundaryml.com";

#[cfg(feature = "cloud")]
pub const DEFAULT_STUDIO_URL: &str = "https://cloud.boundaryml.com";

#[cfg(feature = "auth")]
pub fn endpoint(configured: Option<&str>) -> error::Result<Endpoint> {
    let override_url = baml_env::string_var("BOUNDARY_API_URL")
        .map_err(|_| Error::Endpoint("BOUNDARY_API_URL is not valid Unicode"))?;
    Endpoint::resolve(override_url.as_deref(), configured)
}

#[cfg(feature = "auth")]
pub fn store(endpoint: &Endpoint) -> Store {
    let home = baml_env::baml_home_from(baml_env::os_var("BAML_HOME"), dirs::home_dir());
    Store::in_home(endpoint, &home)
}

#[cfg(feature = "cloud")]
pub fn services_endpoint(api: &Endpoint) -> error::Result<Endpoint> {
    let override_url = baml_env::string_var("BOUNDARY_CLOUD_SERVICES_URL")
        .map_err(|_| Error::Endpoint("Boundary services URL is not valid Unicode"))?;
    match override_url.as_deref() {
        Some(url) => Endpoint::parse(url).map_err(|_| {
            Error::Endpoint(
                "Boundary services URL must be an HTTPS base URL, or HTTP on loopback, without credentials, query or fragment",
            )
        }),
        None if api.as_str() == DEFAULT_API_URL => Endpoint::parse(DEFAULT_SERVICES_URL),
        None => Err(Error::Endpoint(
            "Boundary services URL is required when the API URL is not Boundary's own",
        )),
    }
}

#[cfg(feature = "cloud")]
pub fn studio_endpoint(api: &Endpoint) -> error::Result<Option<Endpoint>> {
    let override_url = baml_env::string_var("BOUNDARY_STUDIO_URL")
        .map_err(|_| Error::Endpoint("BOUNDARY_STUDIO_URL is not valid Unicode"))?;
    match override_url.as_deref() {
        Some(url) => Endpoint::parse(url).map(Some).map_err(|_| {
            Error::Endpoint(
                "BOUNDARY_STUDIO_URL must be an HTTPS base URL, or HTTP on loopback, without credentials, query or fragment",
            )
        }),
        None if api.as_str() == DEFAULT_API_URL => Endpoint::parse(DEFAULT_STUDIO_URL).map(Some),
        None => Ok(None),
    }
}
