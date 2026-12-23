// The error is reported at this attachment, with related notes at the hook's
// `maximum` parameter (in hooks.baml) and this target's `limit` parameter.
/// baml:$trace=capture_search
function search(query: string, limit: int = 10) -> string { query }
