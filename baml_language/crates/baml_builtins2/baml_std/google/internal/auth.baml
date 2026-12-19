function gcp_access_token(credentials_json: string?, scope: string) -> string {
    ai.internal._gcp_access_token(credentials_json, scope)
}

function gcp_project_id(credentials_json: string?) -> string? {
    ai.internal._gcp_project_id(credentials_json)
}

function gcp_quota_project_id(credentials_json: string?) -> string? {
    ai.internal._gcp_quota_project_id(credentials_json)
}
