//baml:effects Net
//rust:async
rust function _gcp_access_token(credentials_json: string?, scope: string) -> string
    throws baml.errors.Io | baml.errors.AccessError

rust function _describe_unreadable_credential_file(
    setting: string,
    value: string,
    read_error: string,
    document_option: string,
) -> string throws never

//baml:effects Net
//rust:async
rust function _gcp_project_id(credentials_json: string?) -> string?
    throws baml.errors.Io | baml.errors.AccessError

//baml:effects Net
//rust:async
rust function _gcp_quota_project_id(credentials_json: string?) -> string? throws never

//baml:effects Net
//rust:async
rust function _aws_sign_request(
    request: baml.http.Request,
    service: string,
    region: string?,
    profile: string?,
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
) -> baml.http.Request throws baml.errors.Io | baml.errors.AccessError

//baml:effects Net
//rust:async
rust function _aws_resolve_region(region: string?, profile: string?) -> string? throws never
