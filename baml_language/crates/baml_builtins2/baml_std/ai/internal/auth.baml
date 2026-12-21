// Provider authentication primitives, implemented in Rust (`crates/sys_auth`)
// because they need cryptography the stdlib does not have: RS256 JWT signing
// for Google Cloud, HMAC-SHA256 for AWS SigV4.
//
// These are the seams the built-in `google.*` / `aws.*` clients wrap
// (`google.internal.gcp_access_token`, `aws.internal.sign_request`); everything
// else about a provider request — URLs, bodies, headers, parsing — is BAML.
// Internal to the `ai` package; not intended to be called directly.

/// (internal) Mints a Google Cloud OAuth2 access token for `scope`, returning the bare
/// token (the caller builds the `Bearer` header).
///
/// `credentials_json` is an inline credential JSON document — service account,
/// authorized user, workload identity federation, or impersonated service
/// account: the same documents `GOOGLE_APPLICATION_CREDENTIALS` accepts. It is
/// used as-is: a broken document raises instead of silently falling back.
/// `null` runs the Application Default Credentials chain
/// (`GOOGLE_APPLICATION_CREDENTIALS`, the well-known ADC config file, the
/// gcloud config file, then the GCE metadata server).
///
/// Tokens are cached process-wide until shortly before expiry, so repeated
/// calls with the same credentials and scope do not re-mint.
//baml:effects Net
//rust:async
rust function _gcp_access_token(credentials_json: string?, scope: string) -> string
    throws baml.errors.Io | baml.errors.AccessError

/// (internal) Why the credential-file option `setting` names no readable
/// file, from its `value` and the error `read_error` reading it raised.
///
/// A credential document or token put there by mistake must not reach the
/// error, so the value is quoted, with `read_error` (which repeats it), only
/// when it is plainly a path to a `.json` file. A document is named as one,
/// with `document_option` as where it goes; anything else is described by its
/// length.
rust function _describe_unreadable_credential_file(
    setting: string,
    value: string,
    read_error: string,
    document_option: string,
) -> string throws never

/// (internal) Resolves the Google Cloud project id from `credentials_json`
/// when it carries one, else from the google-auth chain
/// (`GOOGLE_CLOUD_PROJECT` / `GCLOUD_PROJECT`, the ADC and gcloud config
/// files, the metadata server). With `credentials_json`, the ADC credential
/// files are skipped: they hold other identities, whose project is not the
/// token's.
///
/// An absent source is skipped. A source that cannot be used (a document that
/// is not one, an unreadable `GOOGLE_APPLICATION_CREDENTIALS`) raises the
/// error `_gcp_access_token` would, rather than being skipped for another
/// source's project.
///
/// # Returns
///
/// The project id, or `null` when it is not discoverable — the caller decides
/// whether that is fatal.
//baml:effects Net
//rust:async
rust function _gcp_project_id(credentials_json: string?) -> string?
    throws baml.errors.Io | baml.errors.AccessError

/// (internal) Resolves the quota/billing project for the
/// `x-goog-user-project` header, matching google-auth's `Credentials.apply`:
/// `GOOGLE_CLOUD_QUOTA_PROJECT` always wins, then the credential document's
/// `quota_project_id`.
///
/// Discovery is best-effort and never fails.
///
/// # Returns
///
/// The quota project id, or `null` when it is not discoverable.
//baml:effects Net
//rust:async
rust function _gcp_quota_project_id(credentials_json: string?) -> string? throws never
