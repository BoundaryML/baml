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
function _gcp_access_token(credentials_json: string?, scope: string) -> string
    throws baml.errors.Io | baml.errors.AccessError
{
    $rust_io_function
}

/// (internal) Why the credential-file option `setting` names no readable
/// file, from its `value` and the error `read_error` reading it raised.
///
/// A credential document or token put there by mistake must not reach the
/// error, so the value is quoted, with `read_error` (which repeats it), only
/// when it is plainly a path to a `.json` file. A document is named as one,
/// with `document_option` as where it goes; anything else is described by its
/// length.
function _describe_unreadable_credential_file(
    setting: string,
    value: string,
    read_error: string,
    document_option: string,
) -> string throws never {
    $rust_function
}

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
function _gcp_project_id(credentials_json: string?) -> string?
    throws baml.errors.Io | baml.errors.AccessError
{
    $rust_io_function
}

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
function _gcp_quota_project_id(credentials_json: string?) -> string? throws never {
    $rust_io_function
}

/// (internal) SigV4-signs `request` for `service` and returns it with the signature
/// headers applied (`authorization`, `x-amz-date`, and `x-amz-security-token`
/// for session credentials).
///
/// The signature covers the request's method, URL, headers, and body, so this
/// must be the LAST mutation of the request — anything added afterwards
/// invalidates it.
///
/// Credentials come from `access_key_id` + `secret_access_key` (+ optional
/// `session_token`), else, when none of them is set, from the AWS provider
/// chain: environment, shared config/credentials files (static keys,
/// `credential_process`, SSO cache), the container endpoint, then EC2 IMDS. A
/// key pair missing a half, or a session token without one, raises
/// `AccessError`.
//baml:effects Net
function _aws_sign_request(
    request: baml.http.Request,
    service: string,
    region: string?,
    profile: string?,
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
) -> baml.http.Request throws baml.errors.Io | baml.errors.AccessError {
    $rust_io_function
}

/// (internal) Resolves the AWS region: `region` when set, else `AWS_REGION`,
/// `AWS_DEFAULT_REGION`, or the active profile's `region` key.
///
/// Discovery is best-effort and never fails.
///
/// # Returns
///
/// The region, or `null` when it is not discoverable.
//baml:effects Net
function _aws_resolve_region(region: string?, profile: string?) -> string? throws never {
    $rust_io_function
}
