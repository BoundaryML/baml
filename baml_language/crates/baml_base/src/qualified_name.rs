//! Names of standard library items that SDK generators treat specially.

/// FQN (as a display string) of the recursive `json` type alias defined in
/// `baml_builtins2/baml_std/baml/json/json.baml`.
///
/// Used as a sentinel across Phases 3 and 6 to short-circuit alias-body
/// recursion for output-format rendering, SAP streaming, and Python codegen.
pub const BAML_JSON_JSON: &str = "baml.json.json";

/// Canonical host-facing typed AI stream. SDK generators share this identity
/// rather than carrying independent string literals.
pub const AI_STREAM_STREAM: &str = "ai.stream.Stream";

/// Canonical bound LLM call specification capability.
pub const AI_FUNCTION_SPEC: &str = "ai.FunctionSpec";
