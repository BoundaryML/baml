type WrapperErrorStage = "dispatch"
    | "parse"
    | "management_command"
    | "preflight"
    | "execute"
    | "selection"
    | "acquisition"
    | "status_acquisition"
    | "freshness"
    | "refresh"
    | "version"
    | "self_update"
    | "child_launch";

type WrapperErrorCategory = "usage"
    | "invalid_selection"
    | "project_not_found"
    | "configuration"
    | "io"
    | "timeout"
    | "invalid_argument"
    | "other";

type WrapperErrorDisposition = "propagated" | "recovered" | "terminal";

function wrapper_error_category(error: unknown) -> WrapperErrorCategory throws never {
    match (error) {
        root.clap.Error => "usage",
        InvalidToolchainVersion => "invalid_selection",
        ProjectNotFound => "project_not_found",
        MissingConfigurationField
            | baml.errors.ParseError
            | baml.toml.ParseError
            | baml.json.ParseError
            | baml.json.DecodeError
            | baml.json.SerializationError =>
        {
            "configuration"
        },
        baml.errors.Io => "io",
        baml.errors.Timeout => "timeout",
        baml.errors.InvalidArgument | baml.regex.Error => "invalid_argument",
        _ => "other",
    }
}

function record_wrapper_error(
    stage: WrapperErrorStage,
    category: WrapperErrorCategory,
    disposition: WrapperErrorDisposition,
) -> null throws never {
    wrapper_error(
        $trace = trace.empty_span().context(
            metadata = {
                "wrapper.error.stage": stage,
                "wrapper.error.category": category,
                "wrapper.error.disposition": disposition,
            },
        ),
    )
}

function wrapper_error() -> null throws never {
    null
}
