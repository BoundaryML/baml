use std::sync::Arc;

use async_trait::async_trait;
use indexmap::IndexMap;
use sys_types::runtime_io::RuntimeIo;

const CREDENTIAL_REQUEST_TIMEOUT_NANOS: i64 = 5_000_000_000;

#[cfg(not(target_arch = "wasm32"))]
const CREDENTIAL_PROCESS_OPT_IN: &str = "BAML_AWS_CREDENTIAL_PROCESS";

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn split_command(command: &str) -> Option<Vec<String>> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut has_current = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars();

    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some(_) => match c {
                '"' => quote = None,
                '\\' => match chars.next() {
                    Some(next @ ('"' | '\\' | '$' | '`')) => current.push(next),
                    Some(next) => {
                        current.push('\\');
                        current.push(next);
                    }
                    None => return None,
                },
                _ => current.push(c),
            },
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    has_current = true;
                }
                '\\' => {
                    let next = chars.next()?;
                    current.push(next);
                    has_current = true;
                }
                c if c.is_whitespace() => {
                    if has_current {
                        parts.push(std::mem::take(&mut current));
                        has_current = false;
                    }
                }
                _ => {
                    current.push(c);
                    has_current = true;
                }
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if has_current {
        parts.push(current);
    }
    if parts.is_empty() { None } else { Some(parts) }
}

pub(crate) struct BamlAuthIo {
    pub(crate) io: Arc<dyn RuntimeIo>,
}

impl BamlAuthIo {
    async fn env_var(&self, key: &str) -> Option<String> {
        self.io.env_get(key.to_string()).await.ok().flatten()
    }

    async fn file_text(&self, path: &str) -> Option<String> {
        self.io.fs_read(path.to_string()).await.ok()
    }

    async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: String,
    ) -> Result<(u16, String), String> {
        let mut header_map = IndexMap::new();
        for (k, v) in headers {
            header_map.insert(k.clone(), v.clone());
        }
        let request = sys_types::generated::owned::http::Request {
            method: method.to_string(),
            url: url.to_string(),
            headers: header_map,
            body,
            timeout: None,
            connect_timeout: None,
        };
        let resp = self
            .io
            .http__send(
                request,
                Arc::new(num_bigint::BigInt::from(CREDENTIAL_REQUEST_TIMEOUT_NANOS)),
                Arc::new(num_bigint::BigInt::from(0)),
            )
            .await
            .map_err(|e| e.to_string())?;
        let text = sys_types::resource::HttpBodyResource::text(Arc::clone(&resp._body))
            .resolve()
            .await
            .map_err(|e| e.to_string())?;
        Ok((u16::try_from(resp.status_code).unwrap_or(0), text))
    }
}

#[async_trait]
impl google_cloud_auth::TokenIo for BamlAuthIo {
    async fn env(&self, key: &str) -> Option<String> {
        self.env_var(key).await
    }

    async fn read_file(&self, path: &str) -> Option<String> {
        self.file_text(path).await
    }

    async fn http(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &str,
    ) -> Result<google_cloud_auth::HttpResponse, google_cloud_auth::AuthError> {
        let (status, body) = self
            .request(method, url, headers, body.to_string())
            .await
            .map_err(google_cloud_auth::AuthError::Io)?;
        Ok(google_cloud_auth::HttpResponse { status, body })
    }
}

#[async_trait]
impl aws_config::CredentialIo for BamlAuthIo {
    async fn env(&self, key: &str) -> Option<String> {
        self.env_var(key).await
    }

    async fn read_file(&self, path: &str) -> Option<String> {
        self.file_text(path).await
    }

    async fn http(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<aws_config::HttpResponse, aws_config::ConfigError> {
        let (status, body) = self
            .request(method, url, headers, String::new())
            .await
            .map_err(aws_config::ConfigError::Io)?;
        Ok(aws_config::HttpResponse { status, body })
    }

    async fn run_command(
        &self,
        command: &str,
    ) -> Result<aws_config::CommandOutput, aws_config::ConfigError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let opted_in = match self.env_var(CREDENTIAL_PROCESS_OPT_IN).await {
                Some(v) if !v.trim().is_empty() => baml_env::parse_bool(&v).ok_or_else(|| {
                    aws_config::ConfigError::Io(format!(
                        "{CREDENTIAL_PROCESS_OPT_IN} must be a boolean \
                         (1/true/yes/on or 0/false/no/off), got {v:?}"
                    ))
                })?,
                _ => false,
            };
            if !opted_in {
                return Err(aws_config::ConfigError::Io(format!(
                    "credential_process is disabled: it runs an arbitrary command outside BAML's \
                     IO sandbox, so it is opt-in. Set {CREDENTIAL_PROCESS_OPT_IN}=1 to allow it."
                )));
            }
            let argv = split_command(command).ok_or_else(|| {
                aws_config::ConfigError::Io(
                    "credential_process is not a runnable command line (empty, or an unterminated \
                     quote)"
                        .to_string(),
                )
            })?;
            let output = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .output()
                .map_err(|e| {
                    aws_config::ConfigError::Io(format!("failed to spawn credential_process: {e}"))
                })?;
            Ok(aws_config::CommandOutput {
                status: output.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = command;
            Err(aws_config::ConfigError::Io(
                "credential_process is not supported on wasm".into(),
            ))
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::split_command;

    #[test]
    fn splits_a_plain_command_line() {
        assert_eq!(
            split_command("aws-vault exec prod --json"),
            Some(vec![
                "aws-vault".to_string(),
                "exec".to_string(),
                "prod".to_string(),
                "--json".to_string(),
            ])
        );
    }

    #[test]
    fn honors_quotes_and_escapes() {
        assert_eq!(
            split_command(r#"/usr/bin/creds --profile "my profile" --note 'a b' --path a\ b"#),
            Some(vec![
                "/usr/bin/creds".to_string(),
                "--profile".to_string(),
                "my profile".to_string(),
                "--note".to_string(),
                "a b".to_string(),
                "--path".to_string(),
                "a b".to_string(),
            ])
        );
    }

    #[test]
    fn shell_metacharacters_stay_in_one_argument() {
        assert_eq!(
            split_command("creds '; rm -rf /'"),
            Some(vec!["creds".to_string(), "; rm -rf /".to_string()])
        );
    }

    #[test]
    fn rejects_unrunnable_command_lines() {
        assert_eq!(split_command(""), None);
        assert_eq!(split_command("   "), None);
        assert_eq!(split_command("creds \"unterminated"), None);
    }
}
