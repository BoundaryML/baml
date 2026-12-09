//! `TypeScriptFunction` — shared top-level factory binding.
//!
//! Rendered as `export const <name> = defineFunction(...)` with a `_sync`
//! blocking sibling. The fields (`param_names`, `arg_tys`, …) carry the data the
//! renderer needs to emit the typed cast.

use std::{collections::BTreeMap, rc::Rc};

use baml_sdkgen_types::{FunctionArgumentDefault, Ty};

/// Async/sync marker carried by factory bindings. Each BAML `Function`
/// (and each of its companions) fans out into one async binding (the plain
/// name) and one blocking `_sync` binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncAsync {
    Sync,
    Async,
}

pub(crate) struct TypeScriptFunction {
    /// TS identifier. Async form = BAML name verbatim; blocking form =
    /// `<name>_sync`. Companion forms (`foo$stream`, `foo_spec`) are also
    /// `TypeScriptFunction` stubs.
    pub(crate) name: String,
    /// FQN passed as the first arg to `defineFunction`. Carries the
    /// `@<suffix>` tail for companions.
    pub(crate) baml_fqn: String,
    /// `Sync` or `Async`.
    pub(crate) mode: SyncAsync,
    /// Inline parameter-name list.
    pub(crate) param_names: Vec<String>,
    /// Parameter types matching `param_names`. Consumed when rendering the
    /// binding's `as (...) => ...` surface type in `index.ts`.
    pub(crate) arg_tys: Vec<Ty>,
    /// Default metadata matching `param_names`. `None` means the parameter
    /// remains positional; `Some` means it is rendered in the final `$opts`
    /// object and omitted from positional slots.
    pub(crate) arg_defaults: Vec<Option<FunctionArgumentDefault>>,
    /// Return type, consumed when rendering the binding's surface type.
    pub(crate) return_ty: Ty,
    /// `TypeVar` names declared on this function.
    pub(crate) generic_params: Vec<String>,
    /// Joined `///` doc-comment lines from the BAML function declaration.
    pub(crate) docstring: Option<String>,
    /// Unqualified leaf names of the function's inferred thrown types.
    pub(crate) raises_names: Vec<String>,
    /// When the signature reads `T.Item`: the signature with each
    /// projection kept, written as a conditional type over `T`.
    pub(crate) projection: Option<Rc<TsProjection>>,
}

/// A signature that reads `T.Item` (`T` a type parameter bounded by an
/// interface): its types with each projection kept, and what each
/// projection is per implementation.
#[derive(Debug)]
pub(crate) struct TsProjection {
    /// The parameter types, in `param_names` order, projections kept.
    pub(crate) arg_tys: Vec<Ty>,
    pub(crate) return_ty: Ty,
    /// Per projected type parameter and member (`("T", "Item")`), one
    /// branch per implementation, in the order the conditional tests them.
    pub(crate) branches: BTreeMap<(String, String), Vec<TsProjectionBranch>>,
}

/// `T extends <pattern> ? <binding> : …` for one implementation.
#[derive(Debug)]
pub(crate) struct TsProjectionBranch {
    /// The implementing type (`Wrap<U>`).
    pub(crate) pattern: Ty,
    /// The implementation's own type parameters, written `infer U` in the
    /// pattern.
    pub(crate) params: Vec<String>,
    /// What the member is for this implementation (`U[]`).
    pub(crate) binding: Ty,
}
