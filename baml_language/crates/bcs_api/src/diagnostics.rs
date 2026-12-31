use std::{fmt, sync::Arc};

use crate::{Error, credentials::RenewalError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialSource {
    ApiKey,
    SavedLogin,
    Configured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Query,
    Authentication,
    Management,
}
impl Operation {
    fn description(self) -> &'static str {
        match self {
            Self::Query => "the cloud query",
            Self::Authentication => "the authentication request",
            Self::Management => "the cloud request",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    QueryFailed,
    AuthenticationFailed,
    CloudCommandFailed,
}
impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::QueryFailed => "Query failed.",
            Self::AuthenticationFailed => "Authentication command failed.",
            Self::CloudCommandFailed => "Cloud command failed.",
        })
    }
}

/// Only diagnostic-safe context: never credentials, grants, SQL or response bodies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub endpoint: Option<crate::Endpoint>,
    pub source: CredentialSource,
    pub operation: Operation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    AuthenticationRejected,
    PermissionDenied,
    MissingCredentials,
    InvalidConfiguration(&'static str),
    RequestEncoding,
    CredentialStorage,
    InvalidStoredLogin,
    Timeout,
    Transport,
    InvalidResponse(&'static str),
    RenewalInterrupted,
    RequestRejected(u16),
    LoginExpired,
    LoginDenied,
}
impl FailureKind {
    fn from_status(status: u16) -> Self {
        match status {
            401 => Self::AuthenticationRejected,
            403 => Self::PermissionDenied,
            status => Self::RequestRejected(status),
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::AuthenticationRejected => "BOUNDARY_AUTH_REJECTED",
            Self::PermissionDenied => "BOUNDARY_PERMISSION_DENIED",
            Self::MissingCredentials => "BOUNDARY_CREDENTIAL_REQUIRED",
            Self::InvalidConfiguration(_) => "BOUNDARY_CONFIG_INVALID",
            Self::RequestEncoding => "BOUNDARY_REQUEST_ENCODING_FAILED",
            Self::CredentialStorage => "BOUNDARY_CREDENTIAL_STORAGE_UNAVAILABLE",
            Self::InvalidStoredLogin => "BOUNDARY_STORED_LOGIN_INVALID",
            Self::Timeout => "BOUNDARY_TIMEOUT",
            Self::Transport => "BOUNDARY_CONNECTION_FAILED",
            Self::InvalidResponse(_) => "BOUNDARY_RESPONSE_INVALID",
            Self::RenewalInterrupted => "BOUNDARY_RENEWAL_INTERRUPTED",
            Self::RequestRejected(_) => "BOUNDARY_REQUEST_REJECTED",
            Self::LoginExpired => "BOUNDARY_LOGIN_EXPIRED",
            Self::LoginDenied => "BOUNDARY_LOGIN_DENIED",
        }
    }
    fn from_error(error: &Error) -> Self {
        if let Some(status) = error.status() {
            return Self::from_status(status.as_u16());
        }
        match error {
            Error::Transport(error) if error.is_timeout() => Self::Timeout,
            Error::Read(error) if error.kind() == std::io::ErrorKind::TimedOut => Self::Timeout,
            Error::Transport(_) | Error::Read(_) => Self::Transport,
            Error::Storage { .. } => Self::CredentialStorage,
            Error::InvalidStoredLogin { .. } => Self::InvalidStoredLogin,
            Error::Protocol(reason) => Self::InvalidResponse(reason),
            Error::Renewal(RenewalError::MissingAccessToken) => {
                Self::InvalidResponse("Boundary credential renewal returned no usable access token")
            }
            Error::Renewal(RenewalError::Aborted) => Self::RenewalInterrupted,
            Error::MissingCredentials => Self::MissingCredentials,
            Error::LoginExpired => Self::LoginExpired,
            Error::LoginDenied => Self::LoginDenied,
            Error::Endpoint(reason) => Self::InvalidConfiguration(reason),
            Error::Url(_) => {
                Self::InvalidConfiguration("Boundary API URL must be a valid absolute URL")
            }
            Error::EndpointMismatch => Self::InvalidConfiguration(
                "The credential belongs to a different Boundary endpoint",
            ),
            Error::QueryId => Self::InvalidConfiguration("Cloud query ID is invalid"),
            Error::Encode(_) => Self::RequestEncoding,
            // HTTP failures and rejected renewals always have a status above.
            Error::Http(_) | Error::Renewal(RenewalError::Rejected(_)) => unreachable!(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SavedLogin {
    Exists,
    Missing,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: FailureKind,
    pub context: Context,
    pub outcome: Outcome,
    saved_login: SavedLogin,
    api_error: Option<Arc<crate::ApiErrorBody>>,
    credential_store: Option<crate::auth::CredentialStoreLocation>,
}

impl Context {
    pub fn report(&self, source: Error, outcome: Outcome) -> ReportedError {
        let mut diagnostic = self.diagnostic(FailureKind::from_error(&source), outcome);
        diagnostic.api_error = source
            .http_failure()
            .and_then(|failure| failure.body.clone());
        if let Error::Storage { location, .. } | Error::InvalidStoredLogin { location } = &source {
            diagnostic.credential_store = Some(location.clone());
        }
        ReportedError { diagnostic, source }
    }
    fn diagnostic(&self, kind: FailureKind, outcome: Outcome) -> Diagnostic {
        // Recovery discovery runs only on failure, never on an API-key startup path.
        let saved_login = if kind == FailureKind::AuthenticationRejected
            && self.source == CredentialSource::ApiKey
        {
            let session = self
                .endpoint
                .as_ref()
                .map(|endpoint| crate::store(endpoint).read());
            match session {
                Some(Ok(Some(_))) => SavedLogin::Exists,
                Some(Ok(None)) => SavedLogin::Missing,
                None | Some(Err(_)) => SavedLogin::Unreadable,
            }
        } else {
            SavedLogin::Missing
        };
        Diagnostic {
            kind,
            context: self.clone(),
            outcome,
            saved_login,
            api_error: None,
            credential_store: None,
        }
    }
}

/// Retain the transport source for programmatic inspection. CLI rendering uses `diagnostic`.
#[derive(Debug, thiserror::Error)]
#[error("{diagnostic}")]
pub struct ReportedError {
    pub diagnostic: Diagnostic,
    #[source]
    pub source: Error,
}

impl Diagnostic {
    fn api_key_name(&self) -> Option<&'static str> {
        (self.context.operation != Operation::Management).then_some("BOUNDARY_API_KEY")
    }
    fn authentication_choices(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = self.api_key_name();
        match self.context.source {
            CredentialSource::ApiKey => {
                let key = key.unwrap_or("the configured API key");
                writeln!(f, "    • Replace {key} with a valid API key.")?;
                match self.saved_login {
                    SavedLogin::Exists => {
                        writeln!(f, "    • Unset {key} to use your saved Boundary login.")
                    }
                    SavedLogin::Missing => {
                        writeln!(f, "    • Unset {key}, then run `baml cloud auth login`.")
                    }
                    SavedLogin::Unreadable => writeln!(
                        f,
                        "    • Your saved login could not be read. Unset {key}, then run `baml cloud auth login` to restore user authentication."
                    ),
                }
            }
            CredentialSource::SavedLogin => {
                writeln!(f, "    • Run `baml cloud auth login` again.")?;
                if let Some(key) = key {
                    writeln!(f, "    • Set {key} to a valid API key.")?;
                }
                Ok(())
            }
            CredentialSource::Configured => writeln!(
                f,
                "    • Replace the configured credential with a valid credential for this endpoint."
            ),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let operation = self.context.operation;
        match self.kind {
            FailureKind::AuthenticationRejected => {
                let credential = match self.context.source {
                    CredentialSource::ApiKey => {
                        self.api_key_name().unwrap_or("the configured API key")
                    }
                    CredentialSource::SavedLogin => "your saved login",
                    CredentialSource::Configured if operation == Operation::Authentication => {
                        "the authentication request"
                    }
                    CredentialSource::Configured => "the configured credential",
                };
                writeln!(f, "Boundary rejected {credential} (401).")?;
            }
            FailureKind::PermissionDenied => {
                writeln!(f, "Boundary denied {} (HTTP 403).", operation.description())?;
            }
            FailureKind::MissingCredentials => writeln!(
                f,
                "No Boundary credential is available for {}.",
                operation.description()
            )?,
            FailureKind::InvalidConfiguration(reason) => {
                writeln!(f, "Boundary configuration is invalid: {reason}.")?;
            }
            FailureKind::RequestEncoding => writeln!(f, "Could not encode the Boundary request.")?,
            FailureKind::CredentialStorage => {
                if let Some(location) = &self.credential_store {
                    writeln!(
                        f,
                        "Boundary could not access the local credential file at {location}."
                    )?;
                } else {
                    writeln!(f, "Boundary could not access the local credential file.")?;
                }
            }
            FailureKind::InvalidStoredLogin => {
                if let Some(location) = &self.credential_store {
                    writeln!(
                        f,
                        "The saved Boundary login in the local credential file at {location} is invalid."
                    )?;
                } else {
                    writeln!(f, "The saved Boundary login is invalid.")?;
                }
            }
            FailureKind::Timeout => writeln!(
                f,
                "Boundary timed out while processing {}.",
                operation.description()
            )?,
            FailureKind::Transport => writeln!(
                f,
                "Could not communicate with Boundary for {}.",
                operation.description()
            )?,
            FailureKind::InvalidResponse(reason) => {
                writeln!(f, "Boundary returned an invalid response: {reason}.")?;
            }
            FailureKind::RenewalInterrupted => {
                writeln!(f, "Boundary credential renewal did not complete.")?;
            }
            FailureKind::RequestRejected(status) => writeln!(
                f,
                "Boundary rejected {} (HTTP {status}).",
                operation.description()
            )?,
            FailureKind::LoginExpired => writeln!(f, "Login code expired.")?,
            FailureKind::LoginDenied => writeln!(f, "Login was denied in the browser.")?,
        }
        if let Some(endpoint) = self
            .context
            .endpoint
            .as_ref()
            .filter(|endpoint| endpoint.as_str() != crate::auth::DEFAULT_API_URL)
        {
            writeln!(f, "  Endpoint: {}", endpoint.as_str())?;
        }
        if let Some(body) = &self.api_error {
            writeln!(f, "  Code: {}", body.code)?;
            if let Some(message) = &body.message {
                for line in message.lines() {
                    writeln!(f, "  {line}")?;
                }
            }
        }
        writeln!(f, "\n  To continue, choose one:")?;
        match self.kind {
            FailureKind::RequestRejected(400)
                if self
                    .api_error
                    .as_ref()
                    .is_some_and(|body| body.code == "ENVIRONMENT_REQUIRED") =>
            {
                match operation {
                    Operation::Query => writeln!(
                        f,
                        "    • Select an environment with --env <name> and, when needed, --project <org/project>."
                    ),
                    Operation::Authentication | Operation::Management => {
                        writeln!(f, "    • Check the requested project and environment.")
                    }
                }?;
            }
            FailureKind::AuthenticationRejected
                if operation != Operation::Authentication
                    || self.context.source == CredentialSource::ApiKey =>
            {
                self.authentication_choices(f)?;
            }
            FailureKind::AuthenticationRejected
            | FailureKind::LoginExpired
            | FailureKind::LoginDenied => writeln!(
                f,
                "    • Run `baml cloud auth login` again and approve the new code in your browser."
            )?,
            FailureKind::PermissionDenied => {
                if operation == Operation::Authentication {
                    writeln!(
                        f,
                        "    • Ask your Boundary administrator to check authentication access for this deployment."
                    )?;
                } else if operation == Operation::Management {
                    writeln!(
                        f,
                        "    • Ask an administrator of the organization for access, or select another organization with --org."
                    )?;
                } else {
                    writeln!(
                        f,
                        "    • Use a credential with query permission for the selected project and environment."
                    )?;
                }
            }
            FailureKind::MissingCredentials => {
                writeln!(f, "    • Run `baml cloud auth login`.")?;
                if let Some(key) = self.api_key_name() {
                    writeln!(f, "    • Set {key} to a valid API key.")?;
                }
            }
            FailureKind::InvalidConfiguration(reason) if reason.starts_with("Boundary API URL") => {
                writeln!(
                    f,
                    "    • Fix BOUNDARY_API_URL or boundary.api_url in baml.toml."
                )?;
            }
            FailureKind::InvalidConfiguration(reason)
                if reason.starts_with("Boundary services URL") =>
            {
                writeln!(f, "    • Set BOUNDARY_CLOUD_SERVICES_URL.")?;
            }
            FailureKind::InvalidConfiguration(_) => writeln!(
                f,
                "    • Check BOUNDARY_API_URL and [boundary] settings in baml.toml."
            )?,
            FailureKind::RequestEncoding => writeln!(
                f,
                "    • Check the request inputs and BAML client version before retrying."
            )?,
            FailureKind::CredentialStorage => {
                writeln!(
                    f,
                    "    • Check permissions for this file and its parent directory."
                )?;
                if operation != Operation::Authentication {
                    if let Some(key) = self.api_key_name() {
                        writeln!(f, "    • Set {key} to a valid API key.")?;
                    }
                }
            }
            FailureKind::InvalidStoredLogin => {
                writeln!(
                    f,
                    "    • Remove the invalid saved login: run `baml cloud auth logout`, then `baml cloud auth login`."
                )?;
                if let Some(key) = self.api_key_name() {
                    writeln!(f, "    • Set {key} to a valid API key.")?;
                }
            }
            FailureKind::Timeout | FailureKind::Transport => writeln!(
                f,
                "    • Check the endpoint and network connection, then retry the command."
            )?,
            FailureKind::InvalidResponse(_) => writeln!(
                f,
                "    • Check that the endpoint is a Boundary API compatible with this BAML client."
            )?,
            FailureKind::RenewalInterrupted => writeln!(f, "    • Retry the command.")?,
            FailureKind::RequestRejected(429 | 500..=599) => writeln!(
                f,
                "    • Retry the command after Boundary becomes available."
            )?,
            FailureKind::RequestRejected(404) => writeln!(
                f,
                "    • Check the endpoint and requested project/environment, then retry."
            )?,
            FailureKind::RequestRejected(_) => writeln!(
                f,
                "    • Check the command inputs and requested project/environment."
            )?,
        }
        match operation {
            Operation::Query => writeln!(
                f,
                "    • Query local recordings: run `baml local recordings query`."
            )?,
            Operation::Authentication | Operation::Management => {}
        }
        write!(f, "\n  {}", self.outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpFailure;

    fn context(operation: Operation, source: CredentialSource) -> Context {
        Context {
            endpoint: Some(crate::Endpoint::parse("https://api.prod.bcs.boundaryml.com").unwrap()),
            source,
            operation,
        }
    }

    fn rejected(context: &Context, status: u16) -> ReportedError {
        context.report(
            Error::Http(HttpFailure::new(
                reqwest::StatusCode::from_u16(status).unwrap(),
            )),
            Outcome::QueryFailed,
        )
    }

    #[test]
    fn normalized_default_endpoint_is_omitted() {
        for endpoint in [
            crate::auth::DEFAULT_API_URL,
            "https://api.prod.bcs.boundaryml.com/",
            "https://API.PROD.BCS.BOUNDARYML.COM:443/",
        ] {
            let mut context = context(Operation::Query, CredentialSource::SavedLogin);
            context.endpoint = Some(crate::Endpoint::parse(endpoint).unwrap());
            assert_eq!(
                rejected(&context, 401).to_string(),
                r#"Boundary rejected your saved login (401).

  To continue, choose one:
    • Run `baml cloud auth login` again.
    • Set BOUNDARY_API_KEY to a valid API key.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
            );
        }
    }

    #[test]
    fn custom_endpoint_is_displayed() {
        let mut context = context(Operation::Query, CredentialSource::SavedLogin);
        context.endpoint =
            Some(crate::Endpoint::parse("https://proxy.example.test/boundary").unwrap());
        assert_eq!(
            rejected(&context, 401).to_string(),
            r#"Boundary rejected your saved login (401).
  Endpoint: https://proxy.example.test/boundary

  To continue, choose one:
    • Run `baml cloud auth login` again.
    • Set BOUNDARY_API_KEY to a valid API key.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
    }

    #[test]
    fn rejected_key_suggests_the_correct_login_recovery() {
        for (saved_login, expected) in [
            (
                SavedLogin::Exists,
                r#"Boundary rejected BOUNDARY_API_KEY (401).

  To continue, choose one:
    • Replace BOUNDARY_API_KEY with a valid API key.
    • Unset BOUNDARY_API_KEY to use your saved Boundary login.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                SavedLogin::Missing,
                r#"Boundary rejected BOUNDARY_API_KEY (401).

  To continue, choose one:
    • Replace BOUNDARY_API_KEY with a valid API key.
    • Unset BOUNDARY_API_KEY, then run `baml cloud auth login`.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                SavedLogin::Unreadable,
                r#"Boundary rejected BOUNDARY_API_KEY (401).

  To continue, choose one:
    • Replace BOUNDARY_API_KEY with a valid API key.
    • Your saved login could not be read. Unset BOUNDARY_API_KEY, then run `baml cloud auth login` to restore user authentication.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
        ] {
            let message = Diagnostic {
                kind: FailureKind::AuthenticationRejected,
                context: context(Operation::Query, CredentialSource::ApiKey),
                outcome: Outcome::QueryFailed,
                saved_login,
                api_error: None,
                credential_store: None,
            }
            .to_string();
            assert_eq!(message, expected, "saved login: {saved_login:?}");
        }
    }

    #[test]
    fn structured_error_code_and_optional_message_have_exact_diagnostics() {
        for (message, expected) in [
            (
                Some("Select an environment: this credential can query multiple environments."),
                r#"Boundary rejected the cloud query (HTTP 400).
  Code: ENVIRONMENT_REQUIRED
  Select an environment: this credential can query multiple environments.

  To continue, choose one:
    • Select an environment with --env <name> and, when needed, --project <org/project>.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                None,
                r#"Boundary rejected the cloud query (HTTP 400).
  Code: ENVIRONMENT_REQUIRED

  To continue, choose one:
    • Select an environment with --env <name> and, when needed, --project <org/project>.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
        ] {
            let report = context(Operation::Query, CredentialSource::ApiKey).report(
                Error::Http(HttpFailure {
                    status: reqwest::StatusCode::BAD_REQUEST,
                    retry_after: None,
                    body: Some(Arc::new(crate::ApiErrorBody {
                        code: "ENVIRONMENT_REQUIRED".into(),
                        retryable: false,
                        message: message.map(str::to_owned),
                    })),
                }),
                Outcome::QueryFailed,
            );
            assert_eq!(report.to_string(), expected);
            assert!(
                !report
                    .source
                    .http_failure()
                    .unwrap()
                    .body
                    .as_ref()
                    .unwrap()
                    .retryable
            );
        }
    }

    #[test]
    fn a_denied_query_retains_the_public_explanation() {
        let report = context(Operation::Query, CredentialSource::SavedLogin).report(
            Error::Http(HttpFailure {
                status: reqwest::StatusCode::FORBIDDEN,
                retry_after: None,
                body: Some(Arc::new(crate::ApiErrorBody {
                    code: "ACCESS_REQUIRED".into(),
                    retryable: false,
                    message: Some(
                        "User authentication can query only your personal environment.".into(),
                    ),
                })),
            }),
            Outcome::QueryFailed,
        );
        assert_eq!(
            report.to_string(),
            r#"Boundary denied the cloud query (HTTP 403).
  Code: ACCESS_REQUIRED
  User authentication can query only your personal environment.

  To continue, choose one:
    • Use a credential with query permission for the selected project and environment.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
    }

    #[test]
    fn query_failures_have_query_specific_recovery_and_outcomes() {
        let message = rejected(
            &context(Operation::Query, CredentialSource::SavedLogin),
            401,
        )
        .to_string();
        assert_eq!(
            message,
            r#"Boundary rejected your saved login (401).

  To continue, choose one:
    • Run `baml cloud auth login` again.
    • Set BOUNDARY_API_KEY to a valid API key.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
        let message =
            rejected(&context(Operation::Query, CredentialSource::ApiKey), 403).to_string();
        assert_eq!(
            message,
            r#"Boundary denied the cloud query (HTTP 403).

  To continue, choose one:
    • Use a credential with query permission for the selected project and environment.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
    }

    #[test]
    fn classification_keeps_status_and_source_without_guessing_permission_reason() {
        let context = context(Operation::Query, CredentialSource::SavedLogin);
        for (status, expected) in [
            (
                400,
                r#"Boundary rejected the cloud query (HTTP 400).

  To continue, choose one:
    • Check the command inputs and requested project/environment.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                403,
                r#"Boundary denied the cloud query (HTTP 403).

  To continue, choose one:
    • Use a credential with query permission for the selected project and environment.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                404,
                r#"Boundary rejected the cloud query (HTTP 404).

  To continue, choose one:
    • Check the endpoint and requested project/environment, then retry.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                429,
                r#"Boundary rejected the cloud query (HTTP 429).

  To continue, choose one:
    • Retry the command after Boundary becomes available.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
            (
                503,
                r#"Boundary rejected the cloud query (HTTP 503).

  To continue, choose one:
    • Retry the command after Boundary becomes available.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#,
            ),
        ] {
            let report = context.report(
                Error::Http(HttpFailure::new(
                    reqwest::StatusCode::from_u16(status).unwrap(),
                )),
                Outcome::QueryFailed,
            );
            assert_eq!(report.source.status().unwrap().as_u16(), status);
            assert_eq!(report.diagnostic.kind, FailureKind::from_status(status));
            assert_eq!(report.to_string(), expected, "HTTP {status}");
        }
    }

    #[test]
    fn timeout_and_invalid_response_preserve_classification_and_exact_messages() {
        let context = context(Operation::Query, CredentialSource::SavedLogin);
        let report = context.report(
            Error::Read(std::io::Error::from(std::io::ErrorKind::TimedOut)),
            Outcome::QueryFailed,
        );
        assert_eq!(report.diagnostic.kind, FailureKind::Timeout);
        assert_eq!(
            report.to_string(),
            r#"Boundary timed out while processing the cloud query.

  To continue, choose one:
    • Check the endpoint and network connection, then retry the command.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
        let report = context.report(
            Error::Protocol("Cloud query ended without an outcome"),
            Outcome::QueryFailed,
        );
        assert_eq!(report.diagnostic.kind.code(), "BOUNDARY_RESPONSE_INVALID");
        assert_eq!(
            report.to_string(),
            r#"Boundary returned an invalid response: Cloud query ended without an outcome.

  To continue, choose one:
    • Check that the endpoint is a Boundary API compatible with this BAML client.
    • Query local recordings: run `baml local recordings query`.

  Query failed."#
        );
    }

    fn failed_read(arrange: impl FnOnce(&std::path::Path, &crate::Store)) -> (Error, String) {
        let home = tempfile::tempdir().unwrap();
        let endpoint = crate::Endpoint::parse("https://api.prod.bcs.boundaryml.com").unwrap();
        let store = crate::Store::in_home(&endpoint, home.path());
        arrange(home.path(), &store);
        let error = store.read().unwrap_err();
        let location = match &error {
            Error::Storage { location, .. } | Error::InvalidStoredLogin { location } => {
                location.to_string()
            }
            other => panic!("reading the saved login failed with {other:?}"),
        };
        (error, location)
    }

    #[test]
    fn auth_storage_and_login_failures_get_auth_specific_recovery() {
        let context = context(Operation::Authentication, CredentialSource::Configured);
        let (blocked, blocked_at) = failed_read(|home, _| {
            std::fs::create_dir(home.join("login")).unwrap();
            std::fs::write(home.join("login/cache"), b"").unwrap();
        });
        let (invalid, invalid_at) = failed_read(|home, store| {
            store
                .write(&crate::StoredSession {
                    refresh_token: crate::Secret::new("bdry_session_test".into()),
                    caller: crate::Caller {
                        user_id: "test-user".into(),
                        email: "test@example.invalid".into(),
                    },
                })
                .unwrap();
            let [saved] = std::fs::read_dir(home.join("login/cache"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "json")
                })
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            std::fs::write(saved, b"not a login").unwrap();
        });
        for (error, expected) in [
            (
                Error::LoginDenied,
                r#"Login was denied in the browser.

  To continue, choose one:
    • Run `baml cloud auth login` again and approve the new code in your browser.

  Authentication command failed."#
                    .to_owned(),
            ),
            (
                Error::LoginExpired,
                r#"Login code expired.

  To continue, choose one:
    • Run `baml cloud auth login` again and approve the new code in your browser.

  Authentication command failed."#
                    .to_owned(),
            ),
            (
                blocked,
                format!(
                    r#"Boundary could not access the local credential file at {blocked_at}.

  To continue, choose one:
    • Check permissions for this file and its parent directory.

  Authentication command failed."#
                ),
            ),
            (
                invalid,
                format!(
                    r#"The saved Boundary login in the local credential file at {invalid_at} is invalid.

  To continue, choose one:
    • Remove the invalid saved login: run `baml cloud auth logout`, then `baml cloud auth login`.
    • Set BOUNDARY_API_KEY to a valid API key.

  Authentication command failed."#
                ),
            ),
        ] {
            let report = context.report(error, Outcome::AuthenticationFailed);
            let message = report.to_string();
            assert_eq!(message, expected);
        }
    }
}
