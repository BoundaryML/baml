use std::borrow::Cow;

use baml_type::{Literal, Name, StructuralInterface, normalize::TypeContext};
use bex_vm_types::{
    HeapPtr, RealizedTy, TyTemplate, TypeHead, errors::VmInternalError, types::RuntimeImplRule,
};

use crate::{
    BexVm,
    impl_cache::{Answer, CachedImplementation, CachedRule, Query, World},
    type_context::StructuralEquivCtx,
    vec_ext::VecExt,
};

pub(crate) enum RuntimeImplRuleCandidate<'vm> {
    Static(&'vm RuntimeImplRule),
    Borrowed(&'vm RuntimeImplRule),
}

pub(crate) enum ResolvedInterfaceImpl<'vm> {
    Explicit {
        rule: RuntimeImplRuleCandidate<'vm>,
        bindings: Vec<RealizedTy>,
    },
    Structural {
        kind: StructuralInterface,
        interface: TypeHead,
        self_ty: RealizedTy,
    },
}

impl ResolvedInterfaceImpl<'_> {
    pub(crate) fn is_static(&self) -> bool {
        match self {
            Self::Explicit { rule, .. } => rule.is_static(),
            Self::Structural { .. } => false,
        }
    }
}

impl RuntimeImplRuleCandidate<'_> {
    pub(crate) fn is_static(&self) -> bool {
        matches!(self, Self::Static(_))
    }
}

impl std::ops::Deref for RuntimeImplRuleCandidate<'_> {
    type Target = RuntimeImplRule;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Static(rule) | Self::Borrowed(rule) => rule,
        }
    }
}

pub(crate) struct RuleMethodImpl<'r> {
    pub method: Cow<'r, bex_vm_types::types::MethodImpl>,
    pub is_default: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ImplResolver<'vm> {
    vm: &'vm BexVm,
    root_package: Option<bex_vm_types::HeapPtr>,
    additional_package: Option<bex_vm_types::HeapPtr>,
    staged_rules: &'vm [RuntimeImplRule],
}

impl<'vm> ImplResolver<'vm> {
    pub(crate) fn new(vm: &'vm BexVm) -> Self {
        Self {
            vm,
            root_package: None,
            additional_package: None,
            staged_rules: &[],
        }
    }

    pub(crate) fn with_staged_rules(self, rules: &'vm [RuntimeImplRule]) -> Self {
        Self {
            staged_rules: rules,
            ..self
        }
    }

    pub(crate) fn check_sole_implementation(
        self,
        concrete: &RealizedTy,
        interface: bex_vm_types::HeapPtr,
        args: &[RealizedTy],
    ) -> Result<(), String> {
        let bex_vm_types::Object::Interface(declaration) = self.vm.get_object(interface) else {
            return Err("registration target is not an interface".into());
        };
        let head = TypeHead::new(interface, declaration.type_tag);
        let applicable = self
            .rules_for(head, concrete)
            .iter()
            .filter(|(_, rule)| self.requested_rule_args(rule, concrete, args).is_some())
            .count();
        if applicable == 1 {
            Ok(())
        } else {
            Err(format!(
                "overlapping implementations of `{}` for `{concrete}`",
                declaration.name().display_name()
            ))
        }
    }

    pub(crate) fn for_package(vm: &'vm BexVm, package: bex_vm_types::HeapPtr) -> Self {
        Self {
            vm,
            root_package: Some(package),
            additional_package: None,
            staged_rules: &[],
        }
    }

    pub(crate) fn for_value(vm: &'vm BexVm, value: bex_vm_types::Value) -> Self {
        let package = vm.value_runtime_package(value);
        if package.is_null() {
            Self::new(vm)
        } else {
            let lexical = vm.current_runtime_package();
            Self {
                vm,
                root_package: Some(package),
                additional_package: (!lexical.is_null() && lexical != package).then_some(lexical),
                staged_rules: &[],
            }
        }
    }

    fn rules_for(
        self,
        iface: TypeHead,
        receiver: &RealizedTy,
    ) -> Vec<(HeapPtr, RuntimeImplRuleCandidate<'vm>)> {
        let iface_ptr = iface.ptr();
        let mut pointers = Vec::new();
        pointers.extend(self.vm.packages.impl_rules_of(iface_ptr));
        let mut packages = vec![
            self.root_package
                .unwrap_or_else(|| self.vm.current_runtime_package()),
        ];
        packages.extend(self.additional_package);
        let mut seen = std::collections::HashSet::new();
        while let Some(package_ptr) = packages.pop() {
            if package_ptr.is_null() || !seen.insert(package_ptr) {
                continue;
            }
            let Some(package) = self.vm.get_object(package_ptr).as_package() else {
                continue;
            };
            if let Some(rules) = package.impl_rules.get(&iface_ptr) {
                pointers.extend(rules);
            }
            packages.extend(
                package
                    .dependencies()
                    .filter(|&dependency| !self.vm.is_language_package(dependency)),
            );
        }
        let witnesses = match receiver {
            RealizedTy::Class(class, _) => self
                .vm
                .dynamic_dispatch
                .rules_of_class(iface_ptr, class.ptr()),
            _ => self.vm.dynamic_dispatch.rules_of(iface_ptr),
        };
        let mut seen_rules = std::collections::HashSet::new();
        let mut rules = pointers
            .into_iter()
            .chain(witnesses)
            .filter(|rule_ptr| seen_rules.insert(*rule_ptr))
            .filter_map(|rule_ptr| {
                self.vm
                    .get_object(rule_ptr)
                    .as_impl_rule()
                    .map(|rule| (rule_ptr, RuntimeImplRuleCandidate::Borrowed(rule)))
            })
            .collect::<Vec<_>>();
        rules.extend(
            self.staged_rules
                .iter()
                .filter(|rule| rule.interface_head == iface_ptr)
                .map(|rule| (HeapPtr::null(), RuntimeImplRuleCandidate::Borrowed(rule))),
        );
        rules
    }

    fn world(self) -> World {
        let lexical = self.vm.current_runtime_package();
        World {
            root: self.root_package.unwrap_or(lexical),
            additional: self.additional_package,
            lexical,
        }
    }

    fn query<'q>(
        self,
        self_ty: &'q RealizedTy,
        interface: TypeHead,
        args: &'q [RealizedTy],
        assoc: &'q [(Name, RealizedTy)],
    ) -> Option<Query<'q>> {
        self.staged_rules.is_empty().then(|| Query {
            world: self.world(),
            self_ty,
            interface,
            args,
            assoc,
        })
    }

    fn lookup<V: Answer>(self, query: &Query<'_>) -> Result<V, u64> {
        let generation = self.vm.dynamic_dispatch.generation();
        match self.vm.impl_cache.borrow_mut().get::<V>(generation, query) {
            Some(answer) => Ok(answer.clone()),
            None => Err(generation),
        }
    }

    fn store<V: Answer>(self, started: u64, query: &Query<'_>, answer: V) {
        let now = self.vm.dynamic_dispatch.generation();
        self.vm
            .impl_cache
            .borrow_mut()
            .insert(started, now, query, answer);
    }

    fn cached_candidate(self, cached: &CachedRule) -> RuntimeImplRuleCandidate<'vm> {
        let rule = self
            .vm
            .get_object(cached.rule)
            .as_impl_rule()
            .expect("a cached impl rule is an Object::ImplRule");
        if cached.is_static {
            RuntimeImplRuleCandidate::Static(rule)
        } else {
            RuntimeImplRuleCandidate::Borrowed(rule)
        }
    }
}

impl CachedRule {
    fn new(
        rule: HeapPtr,
        candidate: &RuntimeImplRuleCandidate<'_>,
        bindings: &[RealizedTy],
    ) -> Self {
        Self {
            rule,
            is_static: candidate.is_static(),
            bindings: bindings.to_vec(),
        }
    }
}

const MAX_OBLIGATION_DEPTH: usize = 128;

type Obligation = (
    RealizedTy,
    TypeHead,
    Vec<RealizedTy>,
    Vec<(Name, RealizedTy)>,
);

fn concrete_base(ty: &RealizedTy) -> Cow<'_, RealizedTy> {
    match ty {
        RealizedTy::Literal(lit, _) => Cow::Owned(match lit {
            Literal::Int(_) => RealizedTy::Int,
            Literal::Bigint(_) => RealizedTy::Bigint,
            Literal::Float(_) => RealizedTy::Float,
            Literal::String(_) => RealizedTy::String,
            Literal::Bool(_) => RealizedTy::Bool,
        }),
        RealizedTy::EnumVariant(name, _) => Cow::Owned(RealizedTy::Enum(*name)),
        _ => Cow::Borrowed(ty),
    }
}

impl<'vm> ImplResolver<'vm> {
    pub(crate) fn resolve_implementation(
        self,
        self_ty: &RealizedTy,
        interface: TypeHead,
        args: &[RealizedTy],
    ) -> Option<ResolvedInterfaceImpl<'vm>> {
        let base = concrete_base(self_ty);
        let Some(query) = self.query(&base, interface, args, &[]) else {
            return self
                .select_implementation(self_ty, interface, args)
                .map(|(_, resolved)| resolved);
        };
        let started = match self.lookup::<Option<CachedImplementation>>(&query) {
            Ok(answer) => {
                return answer.map(|answer| match answer {
                    CachedImplementation::Explicit(rule) => ResolvedInterfaceImpl::Explicit {
                        rule: self.cached_candidate(&rule),
                        bindings: rule.bindings,
                    },
                    CachedImplementation::Structural(kind) => ResolvedInterfaceImpl::Structural {
                        kind,
                        interface,
                        self_ty: self_ty.clone(),
                    },
                });
            }
            Err(started) => started,
        };
        let selected = self.select_implementation(self_ty, interface, args);
        self.store(
            started,
            &query,
            selected.as_ref().map(|(answer, _)| answer.clone()),
        );
        selected.map(|(_, resolved)| resolved)
    }

    fn select_implementation(
        self,
        self_ty: &RealizedTy,
        interface: TypeHead,
        args: &[RealizedTy],
    ) -> Option<(CachedImplementation, ResolvedInterfaceImpl<'vm>)> {
        if let Some((ptr, rule, bindings)) = self.select_implements_rule(self_ty, interface, args) {
            return Some((
                CachedImplementation::Explicit(CachedRule::new(ptr, &rule, &bindings)),
                ResolvedInterfaceImpl::Explicit { rule, bindings },
            ));
        }
        let kind = self.structural_default(interface, args)?;
        let eligible = match kind {
            StructuralInterface::Compare => {
                self.tuple_compare_eligible(self_ty, interface, &mut Vec::new())
            }
            _ => true,
        };
        if !eligible {
            return None;
        }
        Some((
            CachedImplementation::Structural(kind),
            ResolvedInterfaceImpl::Structural {
                kind,
                interface,
                self_ty: self_ty.clone(),
            },
        ))
    }

    fn structural_default(
        self,
        interface: TypeHead,
        args: &[RealizedTy],
    ) -> Option<StructuralInterface> {
        if !args.is_empty() {
            return None;
        }
        let bex_vm_types::Object::Interface(declaration) = self.vm.get_object(interface.ptr())
        else {
            return None;
        };
        declaration
            .structural_default
            .as_ref()
            .map(|default| default.kind)
    }

    fn tuple_compare_eligible(
        self,
        ty: &RealizedTy,
        compare: TypeHead,
        stack: &mut Vec<Obligation>,
    ) -> bool {
        match &*concrete_base(ty) {
            RealizedTy::Tuple(slots) => slots
                .iter()
                .all(|slot| self.prove(slot, compare, &[], &[], stack)),
            _ => false,
        }
    }

    pub(crate) fn implementation_method(
        self,
        implementation: &ResolvedInterfaceImpl<'_>,
        method: &str,
    ) -> Result<(bex_vm_types::HeapPtr, Vec<RealizedTy>), VmInternalError> {
        match implementation {
            ResolvedInterfaceImpl::Explicit { rule, bindings } => {
                let resolved = self.rule_method_impl(rule, method)?;
                Ok((
                    resolved.method.fqn,
                    self.realize_frame(&resolved.method.frame, bindings)?,
                ))
            }
            ResolvedInterfaceImpl::Structural {
                kind,
                interface,
                self_ty,
            } => {
                debug_assert_eq!(self.structural_default(*interface, &[]), Some(*kind));
                if kind.native_function_for(method).is_some() {
                    let bex_vm_types::Object::Interface(declaration) =
                        self.vm.get_object(interface.ptr())
                    else {
                        unreachable!()
                    };
                    let default = declaration
                        .structural_default
                        .as_ref()
                        .expect("selected structural default");
                    let fn_ptr = default
                        .method_ptr(method)
                        .unwrap_or(bex_vm_types::HeapPtr::null());
                    if fn_ptr.is_null() {
                        return Err(VmInternalError::UnboundInterfaceDefault {
                            interface: declaration.name().display_name().to_string(),
                            method: method.to_string(),
                        });
                    }
                    let frame = if kind.native_type_arg_count() == 0 {
                        Vec::new()
                    } else {
                        vec![self_ty.clone()]
                    };
                    return Ok((fn_ptr, frame));
                }
                let default_fn = self.interface_default(interface.ptr(), method)?;
                Ok((default_fn, vec![self_ty.clone()]))
            }
        }
    }

    pub(crate) fn resolve_implements_rule(
        self,
        concrete_ty: &RealizedTy,
        iface: TypeHead,
        iface_args: &[RealizedTy],
    ) -> Option<(RuntimeImplRuleCandidate<'vm>, Vec<RealizedTy>)> {
        let base = concrete_base(concrete_ty);
        let Some(query) = self.query(&base, iface, iface_args, &[]) else {
            return self
                .select_implements_rule(concrete_ty, iface, iface_args)
                .map(|(_, rule, bindings)| (rule, bindings));
        };
        let started = match self.lookup::<Option<CachedRule>>(&query) {
            Ok(answer) => {
                return answer.map(|rule| (self.cached_candidate(&rule), rule.bindings));
            }
            Err(started) => started,
        };
        let selected = self.select_implements_rule(concrete_ty, iface, iface_args);
        self.store(
            started,
            &query,
            selected
                .as_ref()
                .map(|(ptr, rule, bindings)| CachedRule::new(*ptr, rule, bindings)),
        );
        selected.map(|(_, rule, bindings)| (rule, bindings))
    }

    fn select_implements_rule(
        self,
        concrete_ty: &RealizedTy,
        iface: TypeHead,
        iface_args: &[RealizedTy],
    ) -> Option<(HeapPtr, RuntimeImplRuleCandidate<'vm>, Vec<RealizedTy>)> {
        {
            let iface_ptr = iface.ptr();
            for &rule_ptr in self.vm.packages.impl_rules_of(iface_ptr) {
                let Some(rule) = self.vm.get_object(rule_ptr).as_impl_rule() else {
                    continue;
                };
                if let Some(type_args) = self.requested_rule_args(rule, concrete_ty, iface_args) {
                    return Some((rule_ptr, RuntimeImplRuleCandidate::Static(rule), type_args));
                }
            }
        }

        for (rule_ptr, rule) in self.rules_for(iface, concrete_ty) {
            if let Some(type_args) = self.requested_rule_args(&rule, concrete_ty, iface_args) {
                return Some((rule_ptr, rule, type_args));
            }
        }
        None
    }

    fn requested_rule_args(
        self,
        rule: &RuntimeImplRule,
        concrete_ty: &RealizedTy,
        iface_args: &[RealizedTy],
    ) -> Option<Vec<RealizedTy>> {
        let type_args = self.rule_applies(rule, concrete_ty, iface_args, &mut Vec::new())?;
        let rule_args: Vec<RealizedTy> = rule
            .interface_args
            .iter()
            .map(|t| self.substitute_checked(t, &type_args))
            .collect();
        (iface_args.is_empty() || self.ty_args_equivalent(&rule_args, iface_args))
            .then_some(type_args)
    }

    pub(crate) fn rule_method_impl<'r>(
        self,
        rule: &'r RuntimeImplRule,
        method: &str,
    ) -> Result<RuleMethodImpl<'r>, VmInternalError> {
        use bex_vm_types::types::MethodImpl;
        if let Some(provided) = rule.methods.get(method) {
            return Ok(RuleMethodImpl {
                method: Cow::Borrowed(provided),
                is_default: false,
            });
        }
        let default_fn = self.interface_default(rule.interface_head, method)?;
        let mut frame = Vec::with_capacity(1 + rule.interface_args.len());
        frame.push(rule.for_ty_pattern.clone());
        frame.extend(rule.interface_args.iter().cloned());
        Ok(RuleMethodImpl {
            method: Cow::Owned(MethodImpl {
                fqn: default_fn,
                frame,
            }),
            is_default: true,
        })
    }

    fn interface_default(
        self,
        interface: bex_vm_types::HeapPtr,
        method: &str,
    ) -> Result<bex_vm_types::HeapPtr, VmInternalError> {
        use bex_vm_types::types::ObjectType;
        let head_object = self.vm.get_object(interface);
        let bex_vm_types::Object::Interface(iface) = head_object else {
            return Err(VmInternalError::ImplRuleHeadNotInterface {
                found: ObjectType::of(head_object),
                method: method.to_string(),
            });
        };
        let interface = || iface.name().to_string();
        let Some(method_def) = iface.methods.iter().find(|m| m.name.as_str() == method) else {
            return Err(VmInternalError::UndeclaredInterfaceMethod {
                interface: interface(),
                method: method.to_string(),
            });
        };
        let default_fn = method_def.default_fn;
        if default_fn.is_null() {
            return Err(match method_def.default {
                Some(_) => VmInternalError::UnboundInterfaceDefault {
                    interface: interface(),
                    method: method.to_string(),
                },
                None => VmInternalError::UnprovidedRequiredMethod {
                    interface: interface(),
                    method: method.to_string(),
                },
            });
        }
        Ok(default_fn)
    }

    pub(crate) fn realize_frame(
        self,
        template: &[TyTemplate],
        bound_args: &[RealizedTy],
    ) -> Result<Vec<RealizedTy>, VmInternalError> {
        template
            .iter()
            .map(|t| {
                t.substitute(bound_args, self.vm)
                    .map_err(|e| VmInternalError::TypeSubstitution {
                        message: e.to_string(),
                    })
            })
            .collect()
    }

    pub(crate) fn type_implements(
        self,
        concrete_ty: &RealizedTy,
        iface: TypeHead,
        requested_args: &[RealizedTy],
        requested_assoc: &[(Name, RealizedTy)],
    ) -> bool {
        let base = concrete_base(concrete_ty);
        let Some(query) = self.query(&base, iface, requested_args, requested_assoc) else {
            return self.prove(
                concrete_ty,
                iface,
                requested_args,
                requested_assoc,
                &mut Vec::new(),
            );
        };
        let started = match self.lookup::<bool>(&query) {
            Ok(proven) => return proven,
            Err(started) => started,
        };
        let proven = self.prove(
            concrete_ty,
            iface,
            requested_args,
            requested_assoc,
            &mut Vec::new(),
        );
        self.store(started, &query, proven);
        proven
    }

    fn prove(
        self,
        concrete_ty: &RealizedTy,
        iface: TypeHead,
        requested_args: &[RealizedTy],
        requested_assoc: &[(Name, RealizedTy)],
        stack: &mut Vec<Obligation>,
    ) -> bool {
        let any_class = self
            .vm
            .lang_head(baml_type::normalize::WellKnownHead::AnyClass.item());
        if any_class.is_some_and(|head| head == iface) {
            return matches!(concrete_ty, RealizedTy::Class(..));
        }

        let goal: Obligation = (
            concrete_base(concrete_ty).into_owned(),
            iface,
            requested_args.to_vec(),
            requested_assoc.to_vec(),
        );
        if stack.contains(&goal) || stack.len() >= MAX_OBLIGATION_DEPTH {
            return false;
        }
        stack.push(goal);
        let candidates = self.rules_for(iface, concrete_ty);
        let selected = candidates.into_iter().find_map(|(_, rule)| {
            let bindings = self.rule_applies(&rule, concrete_ty, requested_args, stack)?;
            self.interface_request_matches(&rule, &bindings, requested_args, &[])
                .then_some((rule, bindings))
        });
        let proven = match selected {
            Some((rule, bindings)) => {
                self.interface_request_matches(&rule, &bindings, requested_args, requested_assoc)
            }
            None => {
                requested_assoc.is_empty()
                    && self
                        .structural_default(iface, requested_args)
                        .is_some_and(|kind| match kind {
                            StructuralInterface::Compare => {
                                self.tuple_compare_eligible(concrete_ty, iface, stack)
                            }
                            _ => true,
                        })
            }
        };
        #[allow(unsafe_code)]
        unsafe {
            stack.no_return_pop();
        };
        proven
    }

    fn rule_applies(
        self,
        rule: &RuntimeImplRule,
        concrete_ty: &RealizedTy,
        requested_args: &[RealizedTy],
        stack: &mut Vec<Obligation>,
    ) -> Option<Vec<RealizedTy>> {
        let base = concrete_base(concrete_ty);
        let concrete_ty = &*base;
        let mut bindings: Vec<Option<RealizedTy>> = vec![None; rule.generic_param_bounds.len()];
        if !self.match_template(&rule.for_ty_pattern, concrete_ty, &mut bindings) {
            return None;
        }
        if bindings.iter().any(Option::is_none)
            && !requested_args.is_empty()
            && !self.all_match(&rule.interface_args, requested_args, &mut bindings)
        {
            return None;
        }
        let type_args: Vec<RealizedTy> = bindings.into_iter().collect::<Option<_>>()?;

        for (param, bounds) in rule.generic_param_bounds.iter().enumerate() {
            for bound in bounds {
                let req_args: Vec<RealizedTy> = bound
                    .args
                    .iter()
                    .map(|t| self.substitute_checked(t, &type_args))
                    .collect();
                let req_assoc: Vec<(Name, RealizedTy)> = bound
                    .assoc
                    .iter()
                    .map(|(n, t)| (n.clone(), self.substitute_checked(t, &type_args)))
                    .collect();
                if self.interface_existential_satisfies_bound(
                    &type_args[param],
                    bound.interface,
                    &req_args,
                    &req_assoc,
                ) {
                    continue;
                }
                if !self.prove(
                    &type_args[param],
                    bound.interface,
                    &req_args,
                    &req_assoc,
                    stack,
                ) {
                    return None;
                }
            }
        }
        Some(type_args)
    }

    fn interface_existential_satisfies_bound(
        self,
        concrete_ty: &RealizedTy,
        iface: TypeHead,
        requested_args: &[RealizedTy],
        requested_assoc: &[(Name, RealizedTy)],
    ) -> bool {
        let base = concrete_base(concrete_ty);
        let RealizedTy::Interface(ex_qtn, ex_args, ex_assoc) = base.as_ref() else {
            return false;
        };
        *ex_qtn == iface
            && (requested_args.is_empty() || self.ty_args_equivalent(ex_args, requested_args))
            && self.associated_bindings_equivalent(ex_assoc, requested_assoc)
    }

    fn match_template(
        self,
        pattern: &TyTemplate,
        concrete: &RealizedTy,
        bindings: &mut [Option<RealizedTy>],
    ) -> bool {
        if let Ok(realized) = <&RealizedTy>::try_from(pattern) {
            return StructuralEquivCtx(self.vm).equivalent(realized.as_ty(), concrete.as_ty());
        }

        match pattern {
            TyTemplate::TypeArgRef(n) => {
                match bindings.get_mut(*n as usize) {
                    Some(slot @ None) => {
                        *slot = Some(concrete.clone());
                        true
                    }
                    Some(Some(bound)) => {
                        StructuralEquivCtx(self.vm).equivalent(bound.as_ty(), concrete.as_ty())
                    }
                    None => false,
                }
            }
            TyTemplate::List(inner) => match concrete {
                RealizedTy::List(elem) => self.match_template(inner, elem, bindings),
                _ => false,
            },
            TyTemplate::Map { key, value, .. } => match concrete {
                RealizedTy::Map {
                    key: ckey,
                    value: cvalue,
                    ..
                } => {
                    self.match_template(key, ckey, bindings)
                        && self.match_template(value, cvalue, bindings)
                }
                _ => false,
            },
            TyTemplate::Class(name, args) => match concrete {
                RealizedTy::Class(cname, cargs) => {
                    name == cname && self.all_match(args, cargs, bindings)
                }
                _ => false,
            },
            TyTemplate::Interface(name, args, assoc) => match concrete {
                RealizedTy::Interface(cname, cargs, cassoc) => {
                    name == cname
                        && self.all_match(args, cargs, bindings)
                        && cassoc.iter().all(|(cn, ct)| {
                            assoc
                                .iter()
                                .find(|(an, _)| an == cn)
                                .is_some_and(|(_, at)| self.match_template(at, ct, bindings))
                        })
                }
                _ => false,
            },
            TyTemplate::AssociatedTypeProjection { .. } => false,
            TyTemplate::Function {
                params,
                ret,
                throws,
                ..
            } => match concrete {
                RealizedTy::Function {
                    params: cparams,
                    ret: cret,
                    throws: cthrows,
                    ..
                } => {
                    params.len() == cparams.len()
                        && params.iter().zip(cparams).all(|(p, cp)| {
                            p.name == cp.name
                                && p.mode == cp.mode
                                && self.match_template(&p.ty, &cp.ty, bindings)
                        })
                        && self.match_template(ret, cret, bindings)
                        && self.match_template(throws, cthrows, bindings)
                }
                _ => false,
            },
            TyTemplate::Future(value, error) => match concrete {
                RealizedTy::Future(cvalue, cerror) => {
                    self.match_template(value, cvalue, bindings)
                        && self.match_template(error, cerror, bindings)
                }
                _ => false,
            },
            TyTemplate::Union(parts) => match concrete {
                RealizedTy::Union(cparts) => self.match_union(parts, cparts, bindings),
                _ => false,
            },
            _ => false,
        }
    }

    fn all_match(
        self,
        patterns: &[TyTemplate],
        concretes: &[RealizedTy],
        bindings: &mut [Option<RealizedTy>],
    ) -> bool {
        patterns.len() == concretes.len()
            && patterns
                .iter()
                .zip(concretes)
                .all(|(p, c)| self.match_template(p, c, bindings))
    }

    fn match_union(
        self,
        patterns: &[TyTemplate],
        concretes: &[RealizedTy],
        bindings: &mut [Option<RealizedTy>],
    ) -> bool {
        if patterns.len() != concretes.len() {
            return false;
        }
        self.match_union_rec(
            patterns,
            concretes,
            &mut vec![false; concretes.len()],
            bindings,
        )
    }

    fn match_union_rec(
        self,
        patterns: &[TyTemplate],
        concretes: &[RealizedTy],
        used: &mut [bool],
        bindings: &mut [Option<RealizedTy>],
    ) -> bool {
        let Some((first, rest)) = patterns.split_first() else {
            return true;
        };
        for (i, concrete) in concretes.iter().enumerate() {
            if used[i] {
                continue;
            }
            let snapshot = bindings.to_vec();
            if self.match_template(first, concrete, bindings) {
                used[i] = true;
                if self.match_union_rec(rest, concretes, used, bindings) {
                    return true;
                }
                used[i] = false;
            }
            bindings.clone_from_slice(&snapshot);
        }
        false
    }

    fn interface_request_matches(
        self,
        rule: &RuntimeImplRule,
        bindings: &[RealizedTy],
        requested_args: &[RealizedTy],
        requested_assoc: &[(Name, RealizedTy)],
    ) -> bool {
        let rule_args: Vec<RealizedTy> = rule
            .interface_args
            .iter()
            .map(|t| self.substitute_checked(t, bindings))
            .collect();
        let rule_assoc: Vec<(Name, RealizedTy)> = rule
            .interface_assoc
            .iter()
            .map(|(n, t)| (n.clone(), self.substitute_checked(t, bindings)))
            .collect();
        (requested_args.is_empty() || self.ty_args_equivalent(&rule_args, requested_args))
            && self.associated_bindings_equivalent(&rule_assoc, requested_assoc)
    }

    pub(super) fn ty_args_equivalent(self, a: &[RealizedTy], b: &[RealizedTy]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|(x, y)| StructuralEquivCtx(self.vm).equivalent(x.as_ty(), y.as_ty()))
    }

    pub(super) fn associated_bindings_equivalent(
        self,
        impl_bindings: &[(Name, RealizedTy)],
        requested_bindings: &[(Name, RealizedTy)],
    ) -> bool {
        requested_bindings.is_empty()
            || requested_bindings
                .iter()
                .all(|(requested_name, requested_ty)| {
                    impl_bindings.iter().any(|(impl_name, impl_ty)| {
                        impl_name == requested_name
                            && StructuralEquivCtx(self.vm)
                                .equivalent(impl_ty.as_ty(), requested_ty.as_ty())
                    })
                })
    }
}

impl ImplResolver<'_> {
    fn substitute_checked(self, template: &TyTemplate, env: &[RealizedTy]) -> RealizedTy {
        template.substitute(env, self.vm).unwrap_or_else(|e| {
            debug_assert!(
                !matches!(e, baml_type::SubstituteError::TypeArgRefOutOfRange { .. }),
                "impl rule template is malformed: {e}",
            );
            RealizedTy::unknown()
        })
    }
}

impl ImplResolver<'_> {}

#[cfg(test)]
mod tests {
    use baml_type::{Freshness, Literal};

    use super::*;

    #[test]
    fn concrete_literal_pattern_matches_only_the_literal() {
        let vm = crate::vm::tests::test_vm(Vec::new());
        let resolver = ImplResolver::new(&vm);
        let one = RealizedTy::Literal(Literal::Int(1), Freshness::Regular);
        let pattern = TyTemplate::from(RealizedTy::Literal(Literal::Int(1), Freshness::Regular));
        let mut binds: Vec<Option<RealizedTy>> = Vec::new();
        assert!(resolver.match_template(&pattern, &one, &mut binds));
        assert!(!resolver.match_template(&pattern, &RealizedTy::int(), &mut binds));
    }

    fn defaulted_interface(vm: &mut BexVm, name: &str) -> TypeHead {
        use bex_heap::TlabHolder;
        use bex_vm_types::{Object, types::InterfaceDef};

        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let interface = vm.alloc(Object::Interface(Box::new(InterfaceDef {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new(name)),
            structural_default: Some(bex_vm_types::types::StructuralDefault {
                kind: baml_type::StructuralInterface::ToString,
                methods: vec![(
                    Name::new("to_string"),
                    bex_vm_types::ObjectIndex::from_raw(0),
                )],
                method_ptrs: vec![(Name::new("to_string"), HeapPtr::null())],
            }),
            type_tag,
            args: Vec::new(),
            requires: Vec::new(),
            assoc: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            in_class_only: false,
            owner: HeapPtr::null(),
        })));
        TypeHead::new(interface, type_tag)
    }

    fn int_rule(interface: HeapPtr) -> RuntimeImplRule {
        RuntimeImplRule {
            interface_head: interface,
            for_ty_pattern: TyTemplate::Int,
            generic_param_bounds: Vec::new(),
            interface_args: Vec::new(),
            interface_assoc: Vec::new(),
            methods: indexmap::IndexMap::new(),
            field_links: Box::default(),
        }
    }

    fn register_witness(vm: &mut BexVm, rule: RuntimeImplRule) -> (HeapPtr, HeapPtr) {
        use bex_heap::TlabHolder;
        use bex_vm_types::Object;

        let interface = rule.interface_head;
        let rule = vm.alloc(Object::ImplRule(Box::new(rule)));
        let owner = vm.alloc(Object::String(bex_str::BexStr::from("witness owner")));
        vm.dynamic_dispatch.register_rule(interface, owner, rule);
        (rule, owner)
    }

    fn is_explicit(resolved: Option<&ResolvedInterfaceImpl<'_>>) -> bool {
        matches!(resolved, Some(ResolvedInterfaceImpl::Explicit { .. }))
    }

    fn is_structural(resolved: Option<&ResolvedInterfaceImpl<'_>>) -> bool {
        matches!(resolved, Some(ResolvedInterfaceImpl::Structural { .. }))
    }

    #[test]
    fn explicit_rules_override_implicit_defaults_without_overlapping() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let head = defaulted_interface(&mut vm, "Defaulted");
        let interface = head.ptr();
        let explicit = int_rule(interface);
        {
            let rules = [explicit.clone()];
            let resolver = ImplResolver::new(&vm).with_staged_rules(&rules);
            let selected = resolver
                .resolve_implementation(&RealizedTy::Int, head, &[])
                .expect("explicit rule applies");
            assert!(matches!(selected, ResolvedInterfaceImpl::Explicit { .. }));
            assert!(
                resolver
                    .check_sole_implementation(&RealizedTy::Int, interface, &[])
                    .is_ok()
            );
            let selected = resolver
                .resolve_implementation(&RealizedTy::String, head, &[])
                .expect("default applies to other types");
            assert!(matches!(selected, ResolvedInterfaceImpl::Structural { .. }));
        }
        let overlapping = [explicit.clone(), explicit];
        assert!(
            ImplResolver::new(&vm)
                .with_staged_rules(&overlapping)
                .check_sole_implementation(&RealizedTy::Int, interface, &[])
                .is_err()
        );
        assert_eq!(vm.impl_cache.borrow().len(), 0);
    }

    #[test]
    fn a_registered_witness_replaces_warm_answers() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let head = defaulted_interface(&mut vm, "Defaulted");
        let int = RealizedTy::Int;

        let resolver = ImplResolver::new(&vm);
        assert!(is_structural(
            resolver.resolve_implementation(&int, head, &[]).as_ref()
        ));
        assert!(resolver.resolve_implements_rule(&int, head, &[]).is_none());
        assert!(resolver.type_implements(&int, head, &[], &[]));
        assert_eq!(vm.impl_cache.borrow().len(), 3);
        assert!(is_structural(
            resolver.resolve_implementation(&int, head, &[]).as_ref()
        ));
        assert_eq!(vm.impl_cache.borrow().len(), 3);

        let (rule, _) = register_witness(&mut vm, int_rule(head.ptr()));

        let resolver = ImplResolver::new(&vm);
        assert!(is_explicit(
            resolver.resolve_implementation(&int, head, &[]).as_ref()
        ));
        assert!(resolver.resolve_implements_rule(&int, head, &[]).is_some());
        assert!(resolver.type_implements(&int, head, &[], &[]));
        assert!(
            vm.impl_cache
                .borrow()
                .cached_rules()
                .all(|cached| cached == rule)
        );
    }

    #[test]
    fn an_answer_computed_across_a_generation_bump_is_not_stored() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let head = defaulted_interface(&mut vm, "Defaulted");
        let query = Query {
            world: World {
                root: HeapPtr::null(),
                additional: None,
                lexical: HeapPtr::null(),
            },
            self_ty: &RealizedTy::Int,
            interface: head,
            args: &[],
            assoc: &[],
        };
        let mut cache = crate::impl_cache::ImplCache::default();
        assert!(cache.get::<bool>(0, &query).is_none());
        cache.insert(0, 1, &query, true);
        assert_eq!(cache.len(), 0);
        cache.insert(0, 0, &query, true);
        assert_eq!(cache.get::<bool>(0, &query), Some(&true));
        assert!(cache.get::<bool>(1, &query).is_none());
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn a_collection_forwards_live_answers_and_drops_dead_ones() {
        use bex_vm_types::RootHaverExt as _;

        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let live_head = defaulted_interface(&mut vm, "Live");
        let dead_head = defaulted_interface(&mut vm, "Dead");
        let (live_rule, live_owner) = register_witness(&mut vm, int_rule(live_head.ptr()));
        register_witness(&mut vm, int_rule(dead_head.ptr()));

        let int = RealizedTy::Int;
        let resolver = ImplResolver::new(&vm);
        assert!(is_explicit(
            resolver
                .resolve_implementation(&int, live_head, &[])
                .as_ref()
        ));
        assert!(is_explicit(
            resolver
                .resolve_implementation(&int, dead_head, &[])
                .as_ref()
        ));
        assert_eq!(vm.impl_cache.borrow().len(), 2);

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        roots.extend([live_head.ptr(), dead_head.ptr(), live_rule, live_owner]);
        let gc_heap = std::sync::Arc::clone(&vm.heap);
        #[allow(unsafe_code, reason = "a test drives the collector directly")]
        let (_, _, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };
        let moved_rule = forwarding.get(live_rule).unwrap();
        assert_ne!(
            moved_rule, live_rule,
            "the collection moves the live witness"
        );
        let heap = std::sync::Arc::clone(&vm.heap);
        vm.forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));
        crate::package_load::DynDispatchRoot::new(std::sync::Arc::clone(&vm.dynamic_dispatch))
            .forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));

        assert_eq!(vm.impl_cache.borrow().len(), 1);
        assert_eq!(
            vm.impl_cache.borrow().cached_rules().collect::<Vec<_>>(),
            [moved_rule]
        );
        let live_head = TypeHead::new(forwarding.get(live_head.ptr()).unwrap(), live_head.tag());
        let dead_head = TypeHead::new(forwarding.get(dead_head.ptr()).unwrap(), dead_head.tag());
        let resolver = ImplResolver::new(&vm);
        let Some(ResolvedInterfaceImpl::Explicit { rule, .. }) =
            resolver.resolve_implementation(&int, live_head, &[])
        else {
            panic!("the live witness still applies");
        };
        let moved = vm
            .get_object(moved_rule)
            .as_impl_rule()
            .expect("the moved witness is a rule");
        assert!(std::ptr::eq(&raw const *rule, moved));
        assert!(is_structural(
            resolver
                .resolve_implementation(&int, dead_head, &[])
                .as_ref()
        ));
    }

    #[test]
    fn a_collection_rekeys_answers_under_a_moved_world_root() {
        use bex_heap::TlabHolder;
        use bex_vm_types::{Object, RootHaverExt as _};

        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let head = defaulted_interface(&mut vm, "Defaulted");
        let live_root = vm.alloc(Object::String(bex_str::BexStr::from("live package")));
        let dead_root = vm.alloc(Object::String(bex_str::BexStr::from("dead package")));
        let int = RealizedTy::Int;
        for root in [live_root, dead_root] {
            assert!(is_structural(
                ImplResolver::for_package(&vm, root)
                    .resolve_implementation(&int, head, &[])
                    .as_ref()
            ));
        }
        assert_eq!(vm.impl_cache.borrow().len(), 2);

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        roots.extend([head.ptr(), live_root]);
        let gc_heap = std::sync::Arc::clone(&vm.heap);
        #[allow(unsafe_code, reason = "a test drives the collector directly")]
        let (_, _, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };
        let moved_root = forwarding.get(live_root).unwrap();
        assert_ne!(moved_root, live_root, "the collection moves the live root");
        let heap = std::sync::Arc::clone(&vm.heap);
        vm.forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));

        assert_eq!(vm.impl_cache.borrow().len(), 1);
        let head = TypeHead::new(forwarding.get(head.ptr()).unwrap(), head.tag());
        assert!(is_structural(
            ImplResolver::for_package(&vm, moved_root)
                .resolve_implementation(&int, head, &[])
                .as_ref()
        ));
        assert_eq!(vm.impl_cache.borrow().len(), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn threads_with_warm_answers_see_a_witness_registered_mid_run() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        const WORKERS: usize = 4;
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let head = defaulted_interface(&mut vm, "Defaulted");
        let workers: Vec<BexVm> = (0..WORKERS)
            .map(|_| crate::vm::tests::test_vm_sharing(&vm))
            .collect();
        let registered = AtomicBool::new(false);
        let warmed = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for worker in workers {
                let (registered, warmed) = (&registered, &warmed);
                scope.spawn(move || {
                    let mut warm = false;
                    loop {
                        let after = registered.load(Ordering::Acquire);
                        let explicit = is_explicit(
                            ImplResolver::new(&worker)
                                .resolve_implementation(&RealizedTy::Int, head, &[])
                                .as_ref(),
                        );
                        if after {
                            assert!(explicit, "a warm cache hid a registered witness");
                            break;
                        }
                        if !warm {
                            warm = true;
                            warmed.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                });
            }
            while warmed.load(Ordering::SeqCst) < WORKERS {
                std::hint::spin_loop();
            }
            register_witness(&mut vm, int_rule(head.ptr()));
            registered.store(true, Ordering::Release);
        });
    }
}
