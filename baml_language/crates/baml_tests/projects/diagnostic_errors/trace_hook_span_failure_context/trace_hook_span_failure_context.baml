// `fail_with_context` takes an existing `baml.errors.Context`; a free-form
// map is not one.
function record() -> void {
    trace.start_span("failure").fail_with_context("replacement", { "error": "raw" });
}
