class SignOptions {
    region: string?,
    profile: string?,
    /// Explicit access key, set together with `secret_access_key`: half a key
    /// pair raises rather than signing as the chain's identity.
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
    service: string,
}

/// SigV4-signs `req` and returns it with the signature headers applied
/// (`authorization`, `x-amz-date`, and `x-amz-security-token` for session
/// credentials). Raises if no credentials or no region can be resolved.
///
/// The signature covers the request's method, URL, headers, and body, so this
/// MUST be the last mutation of the request — a header or body change made
/// afterwards invalidates it and the call is rejected with a 403.
///
/// Credentials come from `opts.access_key_id` + `opts.secret_access_key` (+
/// optional `opts.session_token`), else, when none of them is set, from the
/// AWS provider chain: environment, the shared config/credentials files (static
/// keys, `credential_process`, SSO cache), the container endpoint, then EC2
/// IMDS. A key pair missing a half, or a session token without one, raises
/// rather than signing as the chain's identity.
function sign_request(req: baml.http.Request, opts: SignOptions) -> baml.http.Request {
    ai.internal._aws_sign_request(
        req,
        opts.service,
        opts.region,
        opts.profile,
        opts.access_key_id,
        opts.secret_access_key,
        opts.session_token,
    )
}

function resolve_region(region: string?, profile: string?) -> string? {
    ai.internal._aws_resolve_region(region, profile)
}
