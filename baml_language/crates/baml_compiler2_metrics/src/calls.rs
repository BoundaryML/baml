//! The functions each function calls, and the call graph built from them.

use std::collections::{HashMap, HashSet};

use baml_base::{Name, SourceRoot};
use baml_compiler2_ast::{Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    item_data::{function_data, impl_block_data},
    loc::{DeclRef, FunctionLoc, InterfaceLoc},
};
use baml_compiler2_hir_ty::{
    extern_loc::FunctionRef,
    impls::impls_naming_interface,
    infer::{InferenceResult, MemberResolution, MethodCallee, infer_body},
};

/// Every function one function calls, wherever declared.
pub(crate) type Callees<'db> = HashSet<FunctionRef<'db>>;

/// The calls in an ordinary function's body, lambdas included.
pub(crate) fn body_callees<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    body: &ExprBody,
) -> Callees<'db> {
    let inference = infer_body(db, BodyOwnerId::Function(function));
    let viewer = function.file(db).source_root(db);
    collect(
        db,
        viewer,
        inference,
        body,
        body.exprs.iter().map(|(id, _)| id),
    )
}

fn collect<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    inference: &InferenceResult<'db>,
    body: &ExprBody,
    exprs: impl Iterator<Item = ExprId>,
) -> Callees<'db> {
    let mut callees = Callees::default();
    for id in exprs {
        if let Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } = &body.exprs[id]
            && let Some(resolution) = inference.callee_resolution(*callee)
        {
            callees.extend(resolution.callable(db));
            if let MemberResolution::Method {
                callee:
                    MethodCallee::Virtual {
                        interface: DeclRef::Source(interface),
                        method,
                        ..
                    },
                ..
            } = resolution
            {
                callees.extend(
                    implementations(db, viewer, *interface, method)
                        .into_iter()
                        .map(DeclRef::Source),
                );
            }
        }
    }
    callees
}

/// Every method that can answer a virtual call to `interface.method`: the
/// implementations of it in the impl blocks `viewer` can see. Linking a
/// virtual call to all of them is class hierarchy analysis; the interface's
/// own declaration, which also covers an adopted default body, is the
/// resolved callee itself.
fn implementations<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    interface: InterfaceLoc<'db>,
    method: &Name,
) -> Vec<FunctionLoc<'db>> {
    impls_naming_interface(db, viewer, interface)
        .iter()
        .flat_map(|&block| impl_block_data(db, block).methods.iter().copied())
        .filter(|&func| function_data(db, func).name == *method)
        .collect()
}

/// Call-graph facts for one function.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Links {
    pub fan_in: u32,
    pub recursive: bool,
}

/// Fan-in and recursion for each of `functions`, from the calls among them.
///
/// A function is recursive when it calls itself or sits in a larger cycle,
/// which is Sonar's rule: every function in a recursion cycle earns the
/// increment.
pub(crate) fn link<'db>(functions: &[(FunctionLoc<'db>, &Callees<'db>)]) -> Vec<Links> {
    let index: HashMap<FunctionLoc<'db>, usize> = functions
        .iter()
        .enumerate()
        .map(|(i, (loc, _))| (*loc, i))
        .collect();
    let edges: Vec<Vec<usize>> = functions
        .iter()
        .map(|(_, callees)| {
            let mut targets: Vec<usize> = callees
                .iter()
                .filter_map(|callee| match callee {
                    DeclRef::Source(loc) => index.get(loc).copied(),
                    DeclRef::External(_) => None,
                })
                .collect();
            targets.sort_unstable();
            targets
        })
        .collect();

    let mut links = vec![Links::default(); functions.len()];
    for (caller, targets) in edges.iter().enumerate() {
        for &callee in targets {
            if callee == caller {
                links[caller].recursive = true;
            } else {
                links[callee].fan_in += 1;
            }
        }
    }
    for component in baml_compiler2_hir_ty::globals::strongly_connected_components(&edges) {
        if component.len() > 1 {
            for member in component {
                links[member].recursive = true;
            }
        }
    }
    links
}
