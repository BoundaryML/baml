// A hook resolves across files in its declaration namespace: `sig_policy` is
// declared in hook_signatures.baml.
/// baml:$trace=sig_policy
function sig_other_file_target(value: int) -> int { value }
