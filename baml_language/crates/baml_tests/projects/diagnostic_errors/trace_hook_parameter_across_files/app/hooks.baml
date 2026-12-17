// The hook declares `maximum: string` where the target (in another file)
// passes `limit: int`.
function capture_search(query: string, maximum: string, settings: trace.Settings) -> trace.Options throws never { trace.span(inputs = true) }
