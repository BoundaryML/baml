//! `dyn Trait` is a BAML union of the concrete types coerced to it, and each
//! called trait method is a dispatcher matching on that union.
//!
//! Coercions lower to identity, so a concrete type missing from the union is
//! a BAML type error at the coercion site, never a wrong dispatch. Each
//! session records the coercions and dyn calls it lowers; a dependency
//! replay persists them under `BAML_PORT_DIR/dyn/<replay>` and lists the
//! replays it depends on under `BAML_PORT_DIR/deps/<replay>`. The root
//! session sees every crate, so it merges the records of the replays it
//! reaches, links one implementation per (method, concrete type) and
//! repeats until linking discovers nothing new. Replays are cached across
//! probes of independent tests, so records are never merged by directory.
use std::{collections::BTreeMap, env, fs, path::PathBuf};

use hir::def_id::DefId;
use rustc_middle::ty::{self, Instance, Ty, TypingEnv};
use rustc_span::Span;

use crate::{
    Lower, Result, encode,
    ir::{ArmBody, Declaration, Expr, Function, Kind, MatchArm, Pattern, Stmt, Type},
};

pub struct Trait<'tcx> {
    variants: BTreeMap<String, Ty<'tcx>>,
    methods: BTreeMap<String, DefId>,
    signatures: BTreeMap<String, (Vec<Type>, Type)>,
    arms: BTreeMap<(String, String), String>,
}

fn port_dir() -> Option<PathBuf> {
    env::var_os("BAML_PORT_DIR").map(PathBuf::from)
}

/// Record which replays a replay depends on, so the root can reach their records.
pub fn write_manifest(replay: &str, dependencies: impl Iterator<Item = String>) -> Result<()> {
    let Some(dir) = port_dir() else {
        return Ok(());
    };
    let listing: Vec<String> = dependencies.collect();
    persist(dir.join("deps").join(replay), &listing.join("\n"))
}

fn persist(path: PathBuf, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(path, contents).map_err(|e| e.to_string())
}

impl<'tcx> Lower<'_, 'tcx> {
    pub(super) fn dyn_type(&self, t: Ty<'tcx>, span: Span) -> Result<Type> {
        let ty::Dynamic(predicates, ..) = t.kind() else {
            return Err(self.error(span, "trait object"));
        };
        if let Some(function) = self.callable_object(t, span)? {
            return Ok(function);
        }
        let principal = predicates
            .principal()
            .ok_or_else(|| self.error(span, &format!("trait object `{t}` without a trait")))?
            .skip_binder();
        if !principal.args.is_empty() || predicates.projection_bounds().next().is_some() {
            return Err(self.error(span, &format!("generic trait object `{t}`")));
        }
        Ok(Type::Named(self.dyn_union(principal.def_id)?))
    }

    /// `dyn Fn(A) -> R` and its `FnMut` and `FnOnce` siblings are BAML
    /// functions, like the closures coerced to them.
    pub(super) fn callable_object(&self, t: Ty<'tcx>, span: Span) -> Result<Option<Type>> {
        let ty::Dynamic(predicates, ..) = t.kind() else {
            return Ok(None);
        };
        let Some(principal) = predicates.principal() else {
            return Ok(None);
        };
        let principal = self.tcx.instantiate_bound_regions_with_erased(principal);
        let lang = self.tcx.lang_items();
        if ![lang.fn_trait(), lang.fn_mut_trait(), lang.fn_once_trait()]
            .contains(&Some(principal.def_id))
        {
            return Ok(None);
        }
        let ty::Tuple(inputs) = principal.args.type_at(0).kind() else {
            return Err(self.error(span, &format!("callable `{t}` arguments")));
        };
        let output = match predicates.projection_bounds().next() {
            Some(bound) => self
                .tcx
                .instantiate_bound_regions_with_erased(bound)
                .term
                .as_type()
                .ok_or_else(|| self.error(span, &format!("callable `{t}` output")))?,
            None => self.tcx.types.unit,
        };
        Ok(Some(Type::Function(
            inputs
                .iter()
                .map(|t| self.ty(t, span))
                .collect::<Result<_>>()?,
            Box::new(self.ty(output, span)?),
        )))
    }

    /// Only dependency replays persist records; the root keeps its own in memory.
    fn store(&self) -> Option<PathBuf> {
        let prefix = self.instances.borrow().prefix.clone();
        (!prefix.is_empty())
            .then(port_dir)
            .flatten()
            .map(|dir| dir.join("dyn").join(prefix))
    }

    fn dyn_union(&self, id: DefId) -> Result<String> {
        let hash = self.tcx.def_path_hash(id);
        let name = format!(
            "__port_dyn_{:x}_{:x}_{}",
            hash.stable_crate_id().as_u64(),
            hash.local_hash().as_u64(),
            self.tcx.item_name(id)
        );
        let store = self.store();
        let mut instances = self.instances.borrow_mut();
        if !instances.dyn_traits.contains_key(&name) {
            instances.dyn_traits.insert(
                name.clone(),
                Trait {
                    variants: BTreeMap::new(),
                    methods: BTreeMap::new(),
                    signatures: BTreeMap::new(),
                    arms: BTreeMap::new(),
                },
            );
            if let Some(store) = store {
                persist(store.join(&name).join("trait"), &encode::def(self.tcx, id))?;
            }
        }
        Ok(name)
    }

    /// Record every concrete type an unsizing coercion from `source` to
    /// `target` places behind a trait object.
    pub(super) fn record_unsize(
        &self,
        source: Ty<'tcx>,
        target: Ty<'tcx>,
        span: Span,
    ) -> Result<()> {
        let source = self.specialize(source, span)?;
        let target = self.specialize(target, span)?;
        match (source.kind(), target.kind()) {
            (ty::Dynamic(from, ..), ty::Dynamic(to, ..)) => {
                if from.principal_def_id() != to.principal_def_id() {
                    return Err(self.error(span, &format!("trait upcast `{source}` to `{target}`")));
                }
            }
            (_, ty::Dynamic(..)) if self.callable_object(target, span)?.is_some() => {}
            (_, ty::Dynamic(..)) => {
                let Type::Named(union) = self.dyn_type(target, span)? else {
                    unreachable!("trait objects lower to named unions");
                };
                let Type::Named(class) = self.ty(source, span)? else {
                    return Err(self.error(
                        span,
                        &format!("trait object over non-class type `{source}`"),
                    ));
                };
                let fresh = self
                    .instances
                    .borrow_mut()
                    .dyn_traits
                    .get_mut(&union)
                    .expect("registered by dyn_type")
                    .variants
                    .insert(class.clone(), source)
                    .is_none();
                if fresh && let Some(store) = self.store() {
                    let encoded = encode::ty(self.tcx, source).map_err(|e| self.error(span, &e))?;
                    persist(store.join(&union).join("variants").join(&class), &encoded)?;
                }
            }
            (ty::Ref(_, a, _) | ty::RawPtr(a, _), ty::Ref(_, b, _) | ty::RawPtr(b, _)) => {
                self.record_unsize(*a, *b, span)?;
            }
            (ty::Adt(a, x), ty::Adt(b, y)) if a.did() == b.did() => {
                for (x, y) in x.types().zip(y.types()) {
                    if x != y {
                        self.record_unsize(x, y, span)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A call through a vtable becomes a call to the trait method's dispatcher.
    pub(super) fn dyn_call(&self, method: DefId, args: Vec<Expr>, span: Span) -> Result<Kind> {
        let id = self
            .tcx
            .trait_of_assoc(method)
            .ok_or_else(|| self.error(span, "virtual call outside a trait"))?;
        if self.tcx.generics_of(method).own_requires_monomorphization() {
            return Err(self.error(span, "generic method on a trait object"));
        }
        let union = self.dyn_union(id)?;
        let name = self.tcx.item_name(method).to_string();
        let fresh = self
            .instances
            .borrow_mut()
            .dyn_traits
            .get_mut(&union)
            .expect("registered by dyn_union")
            .methods
            .insert(name.clone(), method)
            .is_none();
        if fresh && let Some(store) = self.store() {
            persist(
                store.join(&union).join("methods").join(&name),
                &encode::def(self.tcx, method),
            )?;
        }
        Ok(Kind::Call(format!("{union}__{name}"), args))
    }

    /// Merge the records of dependency sessions, then link each (method,
    /// concrete type) pair once. Returns whether anything new was linked,
    /// which may have queued more functions or dependency replays.
    pub(super) fn link_dyn(&self) -> Result<bool> {
        self.merge_records()?;
        let mut work = Vec::new();
        for (union, entry) in &self.instances.borrow().dyn_traits {
            for (method, &method_id) in &entry.methods {
                for (class, &concrete) in &entry.variants {
                    if !entry.arms.contains_key(&(method.clone(), class.clone())) {
                        work.push((
                            union.clone(),
                            method.clone(),
                            method_id,
                            class.clone(),
                            concrete,
                        ));
                    }
                }
            }
        }
        let linked = !work.is_empty();
        for (union, method, method_id, class, concrete) in work {
            let missing = || {
                format!(
                    "`{concrete}` does not implement `{}`",
                    self.tcx.def_path_str(method_id)
                )
            };
            let args = self.tcx.mk_args(&[concrete.into()]);
            let instance =
                Instance::try_resolve(self.tcx, TypingEnv::fully_monomorphized(), method_id, args)
                    .ok()
                    .flatten()
                    .filter(|i| !matches!(i.def, ty::InstanceKind::Virtual(..)))
                    .ok_or_else(missing)?;
            let signature = self.tcx.instantiate_bound_regions_with_erased(
                self.tcx.normalize_erasing_regions(
                    TypingEnv::fully_monomorphized(),
                    self.tcx
                        .fn_sig(instance.def_id())
                        .instantiate(self.tcx, instance.args),
                ),
            );
            let span = self.tcx.def_span(instance.def_id());
            let params = signature.inputs()[1..]
                .iter()
                .map(|t| self.ty(*t, span))
                .collect::<Result<Vec<_>>>()?;
            let result = self.ty(signature.output(), span)?;
            let Kind::Call(callee, _) = self.call(instance, Vec::new())? else {
                unreachable!("calls lower to named functions");
            };
            let mut instances = self.instances.borrow_mut();
            let entry = instances.dyn_traits.get_mut(&union).expect("listed above");
            let expected = entry
                .signatures
                .entry(method.clone())
                .or_insert_with(|| (params.clone(), result.clone()));
            if *expected != (params, result) {
                return Err(format!(
                    "implementations of `{union}::{method}` lower to different signatures"
                ));
            }
            entry.arms.insert((method, class), callee);
        }
        Ok(linked)
    }

    fn merge_records(&self) -> Result<()> {
        let Some(port) = port_dir() else {
            return Ok(());
        };
        let mut queue: Vec<String> = self
            .instances
            .borrow()
            .dependencies
            .values()
            .map(|r| r.prefix())
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(replay) = queue.pop() {
            if !seen.insert(replay.clone()) {
                continue;
            }
            if let Ok(listing) = fs::read_to_string(port.join("deps").join(&replay)) {
                queue.extend(listing.lines().filter(|l| !l.is_empty()).map(String::from));
            }
            self.merge_replay(&port.join("dyn").join(&replay))?;
        }
        Ok(())
    }

    fn merge_replay(&self, records: &std::path::Path) -> Result<()> {
        let Ok(unions) = fs::read_dir(records) else {
            return Ok(());
        };
        for union in unions {
            let dir = union.map_err(|e| e.to_string())?.path();
            let id = encode::def_id(self.tcx, &read(&dir.join("trait"))?)?;
            let union = self.dyn_union(id)?;
            for (class, text) in entries(&dir.join("variants"))? {
                let concrete = encode::decode_ty(self.tcx, &text)?;
                self.instances
                    .borrow_mut()
                    .dyn_traits
                    .get_mut(&union)
                    .expect("registered above")
                    .variants
                    .entry(class)
                    .or_insert(concrete);
            }
            for (name, text) in entries(&dir.join("methods"))? {
                let method = encode::def_id(self.tcx, &text)?;
                self.instances
                    .borrow_mut()
                    .dyn_traits
                    .get_mut(&union)
                    .expect("registered above")
                    .methods
                    .entry(name)
                    .or_insert(method);
            }
        }
        Ok(())
    }
}

fn read(path: &std::path::Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn entries(dir: &std::path::Path) -> Result<Vec<(String, String)>> {
    let Ok(listing) = fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in listing {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid record name")?
            .to_string();
        out.push((name, read(&path)?));
    }
    Ok(out)
}

/// One union per trait object type and one dispatcher per called method.
pub fn emit(
    traits: &BTreeMap<String, Trait<'_>>,
    declarations: &mut BTreeMap<String, Declaration>,
    functions: &mut Vec<Function>,
) -> Result<()> {
    for (union, entry) in traits {
        if entry.variants.is_empty() {
            return Err(format!("no concrete type reaches trait object `{union}`"));
        }
        declarations.insert(
            union.clone(),
            Declaration::Union(entry.variants.keys().cloned().collect()),
        );
        for method in entry.methods.keys() {
            let unlinked = || format!("trait object dispatch `{union}::{method}` was never linked");
            let (params, result) = entry.signatures.get(method).ok_or_else(unlinked)?;
            let local = |name: &str, ty: Type| Expr {
                ty,
                kind: Kind::Local(name.into()),
            };
            let names: Vec<String> = (0..params.len()).map(|i| format!("arg{i}")).collect();
            let arms = entry
                .variants
                .keys()
                .map(|class| {
                    let callee = entry
                        .arms
                        .get(&(method.clone(), class.clone()))
                        .ok_or_else(unlinked)?;
                    let mut args = vec![local("variant", Type::Named(class.clone()))];
                    args.extend(names.iter().zip(params).map(|(n, t)| local(n, t.clone())));
                    let call = Expr {
                        ty: result.clone(),
                        kind: Kind::Call(callee.clone(), args),
                    };
                    Ok(MatchArm {
                        pattern: Pattern::Binding(
                            "variant".into(),
                            Some(Box::new(Pattern::Type(Type::Named(class.clone())))),
                        ),
                        guard: None,
                        body: if *result == Type::Unit {
                            ArmBody::Statements(vec![Stmt::Eval(call)])
                        } else {
                            ArmBody::Value(call)
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let dispatch = Expr {
                ty: result.clone(),
                kind: Kind::Match(
                    Box::new(local("receiver", Type::Named(union.clone()))),
                    arms,
                ),
            };
            let mut all = vec![("receiver".to_string(), Type::Named(union.clone()))];
            all.extend(names.into_iter().zip(params.iter().cloned()));
            functions.push(Function {
                name: format!("{union}__{method}"),
                params: all,
                result: result.clone(),
                body: vec![if *result == Type::Unit {
                    Stmt::Eval(dispatch)
                } else {
                    Stmt::Return(dispatch)
                }],
            });
        }
    }
    Ok(())
}
