//! How compiled BAML calls a `rust function`.
//!
//! The compiler that makes the call and the generator that writes the Rust side
//! must agree, so both ask [`RustCallAbi::of`].

use baml_base::RustDirective;

use crate::{
    RustFnMeta,
    mir::{RuntimeSignature, TyTemplate},
};

/// An unboxed scalar at a call boundary: `i64`, `f64` or an `i8` bool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarAbi {
    Int,
    Float,
    Bool,
}

impl ScalarAbi {
    const fn of(ty: &TyTemplate) -> Option<Self> {
        match ty {
            TyTemplate::Int => Some(Self::Int),
            TyTemplate::Float => Some(Self::Float),
            TyTemplate::Bool => Some(Self::Bool),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RustCallAbi {
    /// `fn(i64 | f64 | bool, ...) -> i64 | f64 | bool | ()`, for a function that
    /// only handles scalars and throws nothing. A `null` return is `ret: None`.
    ///
    /// With `catch_unwind`, the worker comes first, so that a Rust panic can
    /// become a `UserPanic`, and the caller checks for one.
    BareScalar {
        params: Vec<ScalarAbi>,
        ret: Option<ScalarAbi>,
        catch_unwind: bool,
    },
    /// `fn(worker, argv: *const Value, out: *mut Value)`. `argv` has the
    /// arguments, the type arguments and the return type if there is one here.
    MarshaledSync {
        type_arity: usize,
        return_type: Option<TyTemplate>,
    },
    /// `fn(worker, argv: *const Value) -> *mut c_void`, with `argv` as above.
    /// Returns the operation that the caller waits for.
    Async {
        type_arity: usize,
        return_type: Option<TyTemplate>,
    },
}

impl RustCallAbi {
    /// The shape of the function with `rust` and `signature`.
    ///
    /// `is_stdlib` functions are trusted: their panics abort, and they get no
    /// return type to check their result against.
    pub fn of(
        rust: &RustFnMeta,
        signature: Option<&RuntimeSignature>,
        is_rust_class_method: bool,
        is_stdlib: bool,
    ) -> Self {
        let type_arity = signature.map_or(0, |sig| sig.type_param_names.len());
        let return_type = signature
            .filter(|_| !is_stdlib)
            .map(|sig| sig.return_type.clone());
        if rust.directives.has(RustDirective::Async) {
            return Self::Async {
                type_arity,
                return_type,
            };
        }
        signature
            .filter(|sig| {
                let has_self = sig.param_names.first().is_some_and(|name| name == "self");
                !rust.directives.has(RustDirective::ObjectWrites)
                    && type_arity == 0
                    && is_never(&sig.throws_type)
                    && !(is_rust_class_method && has_self)
            })
            .and_then(|sig| Self::bare_scalar(sig, !is_stdlib))
            .unwrap_or(Self::MarshaledSync {
                type_arity,
                return_type,
            })
    }

    fn bare_scalar(sig: &RuntimeSignature, catch_unwind: bool) -> Option<Self> {
        let ret = ScalarAbi::of(&sig.return_type);
        if ret.is_none() && !is_null(&sig.return_type) {
            return None;
        }
        Some(Self::BareScalar {
            params: sig
                .param_types
                .iter()
                .map(ScalarAbi::of)
                .collect::<Option<_>>()?,
            ret,
            catch_unwind,
        })
    }
}

fn is_null(ty: &TyTemplate) -> bool {
    match ty {
        TyTemplate::Null => true,
        TyTemplate::Union(members) => !members.is_empty() && members.iter().all(is_null),
        _ => false,
    }
}

fn is_never(ty: &TyTemplate) -> bool {
    match ty {
        TyTemplate::Never => true,
        TyTemplate::Union(members) => members.iter().all(is_never),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use baml_base::{Literal, RustDirectives};
    use baml_type::Freshness;

    use super::*;

    fn signature(param: TyTemplate) -> RuntimeSignature {
        RuntimeSignature {
            param_names: vec!["x".into()],
            param_types: vec![param],
            param_has_default: vec![false],
            param_ownership: vec![baml_type::ParamOwnership::Look],
            closure_kind: baml_type::ClosureKind::Shared,
            has_lends: false,
            return_type: TyTemplate::Int,
            throws_type: TyTemplate::Never,
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".into()],
            display_return_type: "int".into(),
        }
    }

    fn abi(param: TyTemplate, directives: RustDirectives, is_stdlib: bool) -> RustCallAbi {
        let rust = RustFnMeta {
            crate_name: None,
            directives,
        };
        RustCallAbi::of(&rust, Some(&signature(param)), false, is_stdlib)
    }

    #[test]
    fn scalars_are_passed_directly_and_user_panics_are_caught() {
        for is_stdlib in [true, false] {
            assert_eq!(
                abi(TyTemplate::Int, RustDirectives::NONE, is_stdlib),
                RustCallAbi::BareScalar {
                    params: vec![ScalarAbi::Int],
                    ret: Some(ScalarAbi::Int),
                    catch_unwind: !is_stdlib,
                }
            );
        }
    }

    #[test]
    fn a_literal_is_not_a_scalar_because_rust_gets_an_enum() {
        let literal = TyTemplate::Literal(Literal::Int(42), Freshness::Regular);
        assert_eq!(
            abi(literal, RustDirectives::NONE, false),
            RustCallAbi::MarshaledSync {
                type_arity: 0,
                return_type: Some(TyTemplate::Int),
            }
        );
    }
}
