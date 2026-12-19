class SignOptions {
    region: string?,
    profile: string?,
    access_key_id: string?,
    secret_access_key: string?,
    session_token: string?,
    service: string,
}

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
