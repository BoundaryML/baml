// Google Cloud authentication for the Vertex AI client.
//
// Thin facade over the pure-BAML Google Cloud OAuth2 / ADC resolver in
// `ai.internal` (`ai/internal/auth_gcp.baml`). Reading a credentials file,
// `GOOGLE_APPLICATION_CREDENTIALS` / `GOOGLE_APPLICATION_CREDENTIALS_CONTENT`,
// and location and project options live in the Vertex AI client.

/// Mints a Google Cloud OAuth2 access token for `scope`, returning the bare
/// token (build `Bearer ${token}` yourself). Raises if no usable credential is
/// found.
///
/// `credentials_json` is an inline credential JSON document — service account,
/// authorized user, workload identity federation, or impersonated service
/// account: the same documents `GOOGLE_APPLICATION_CREDENTIALS` accepts. It is
/// used as-is, so a broken document raises rather than silently falling back.
/// `null` runs the Application Default Credentials chain
/// (`GOOGLE_APPLICATION_CREDENTIALS`, the well-known ADC config file, the
/// gcloud config file, then the GCE metadata server).
///
/// Tokens are cached process-wide until shortly before expiry, so calling this
/// per request is cheap.
function gcp_access_token(credentials_json: string?, scope: string) -> string {
    ai.internal._gcp_access_token(credentials_json, scope)
}

/// Resolves the project id from `credentials_json` when it carries one, else
/// from the google-auth chain (`GOOGLE_CLOUD_PROJECT` / `GCLOUD_PROJECT`, the
/// ADC and gcloud config files, the GCE metadata server; the ADC credential
/// files only without `credentials_json`). `null` means "not
/// discoverable" — the caller reports it. A credential that cannot be used
/// raises the error `gcp_access_token` would.
function gcp_project_id(credentials_json: string?) -> string? {
    ai.internal._gcp_project_id(credentials_json)
}

/// Resolves the quota/billing project for the `x-goog-user-project` header,
/// matching google-auth's `Credentials.apply`: `GOOGLE_CLOUD_QUOTA_PROJECT`
/// always wins, then the credential document's `quota_project_id`.
function gcp_quota_project_id(credentials_json: string?) -> string? {
    ai.internal._gcp_quota_project_id(credentials_json)
}
