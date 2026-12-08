//! Structural validation of a global-ID-addressed [`LinkedMirProgram`].

use baml_bcu::{
    BcuFileId, BcuSpan, FuncId, FuncKey, GlobalId, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, BasicBlock, BlockId, BoundFrame, CellId, Constant, ImplKey, ImplRule,
        InlineCallee, Local, MirFunction, MirFunctionBody, MirFunctionKind, Operand, Place,
        RealizedTy, RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy, Rvalue,
        StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest,
    },
};
use rustc_hash::FxHashSet;

use crate::types::{LinkedMirProgram, MirLinkError, PackageIdx, PackageKind};

/// Verify every global table range, package invariant, span, CFG edge, local
/// bound, inline scope acyclicity, and global ID reference in `program`.
pub(crate) fn validate_program(program: &LinkedMirProgram) -> Result<(), MirLinkError> {
    let validator = Validator { program };
    validator.validate()
}

fn fail(msg: impl Into<String>) -> MirLinkError {
    MirLinkError::ValidationFailed(msg.into())
}

struct Validator<'a> {
    program: &'a LinkedMirProgram,
}

impl Validator<'_> {
    fn validate(&self) -> Result<(), MirLinkError> {
        let p = self.program;
        if p.root_package.as_usize() >= p.packages.len() {
            return Err(fail(format!(
                "root_package {} out of bounds for {} packages",
                p.root_package.raw(),
                p.packages.len()
            )));
        }

        // 1. Validate package table, ranges, edges, and init hooks.
        let mut seen_languages = FxHashSet::default();
        let mut file_cursor = 0u32;
        let mut type_cursor = 0u32;
        let mut global_cursor = 0u32;
        let mut func_cursor = 0u32;
        let mut expected_inits = FxHashSet::default();

        for (i, pkg) in p.packages.iter().enumerate() {
            let expected_idx = PackageIdx::of(i);
            if pkg.idx != expected_idx {
                return Err(fail(format!(
                    "package at index {i} has mismatched idx {}",
                    pkg.idx.raw()
                )));
            }
            if let PackageKind::Language(lang) = pkg.kind
                && !seen_languages.insert(lang)
            {
                return Err(fail(format!("duplicate language package `{lang:?}`")));
            }
            let mut seen_edges = FxHashSet::default();
            for edge in &pkg.edges {
                if !seen_edges.insert(&edge.name) {
                    return Err(fail(format!(
                        "package `{}` has duplicate edge `{}`",
                        pkg.display_name, edge.name
                    )));
                }
                if edge.target.as_usize() >= p.packages.len() {
                    return Err(fail(format!(
                        "package `{}` edge `{}` target {} out of bounds",
                        pkg.display_name,
                        edge.name,
                        edge.target.raw()
                    )));
                }
            }

            Self::check_contiguous_range(
                &pkg.file_range,
                &mut file_cursor,
                &pkg.display_name,
                "file_range",
            )?;
            Self::check_contiguous_range(
                &pkg.type_def_range,
                &mut type_cursor,
                &pkg.display_name,
                "type_def_range",
            )?;
            Self::check_contiguous_range(
                &pkg.global_range,
                &mut global_cursor,
                &pkg.display_name,
                "global_range",
            )?;
            Self::check_contiguous_range(
                &pkg.func_range,
                &mut func_cursor,
                &pkg.display_name,
                "func_range",
            )?;

            for &(init_fn, target_global) in &pkg.global_init_order {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                if !pkg.global_range.contains(&target_global.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order global {} outside {:?}",
                        pkg.display_name,
                        target_global.raw(),
                        pkg.global_range
                    )));
                }
            }
            if let Some(init_fn) = pkg.init_func {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` init_func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                expected_inits.insert(expected_idx);
            }
            if let Some(test_init) = pkg.test_init
                && !pkg.func_range.contains(&test_init.raw())
            {
                return Err(fail(format!(
                    "package `{}` test_init {} outside {:?}",
                    pkg.display_name,
                    test_init.raw(),
                    pkg.func_range
                )));
            }
        }

        if file_cursor as usize != p.files.len() {
            return Err(fail(format!(
                "file_ranges end at {file_cursor} != files.len() {}",
                p.files.len()
            )));
        }
        if type_cursor as usize != p.type_defs.len() {
            return Err(fail(format!(
                "type_def_ranges end at {type_cursor} != type_defs.len() {}",
                p.type_defs.len()
            )));
        }
        for &(wk, tid) in &p.well_known_types {
            if tid.as_usize() >= p.type_defs.len() {
                return Err(fail(format!(
                    "well_known_types[{wk:?}] TypeDefId({}) out of bounds for {} type_defs",
                    tid.raw(),
                    p.type_defs.len()
                )));
            }
        }
        if global_cursor as usize != p.globals.len() {
            return Err(fail(format!(
                "global_ranges end at {global_cursor} != globals.len() {}",
                p.globals.len()
            )));
        }
        if func_cursor as usize != p.funcs.len() {
            return Err(fail(format!(
                "func_ranges end at {func_cursor} != funcs.len() {}",
                p.funcs.len()
            )));
        }

        // Verify ownership tags on global tables match ranges.
        for (i, file) in p.files.iter().enumerate() {
            let owner = file.package;
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(owner).file_range.contains(&raw) {
                return Err(fail(format!(
                    "file {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.type_defs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).type_def_range.contains(&raw)
            {
                return Err(fail(format!(
                    "type_def {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.globals.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).global_range.contains(&raw)
            {
                return Err(fail(format!(
                    "global {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.funcs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(*owner).func_range.contains(&raw)
            {
                return Err(fail(format!(
                    "func {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }

        // Verify `init_order`.
        let mut seen_inits = FxHashSet::default();
        for &pkg in &p.init_order {
            if pkg.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "init_order contains out-of-bounds package {}",
                    pkg.raw()
                )));
            }
            if !seen_inits.insert(pkg) {
                return Err(fail(format!(
                    "init_order contains duplicate package {}",
                    pkg.raw()
                )));
            }
            if !expected_inits.contains(&pkg) {
                return Err(fail(format!(
                    "init_order contains package {} which has no init_func",
                    pkg.raw()
                )));
            }
        }
        if seen_inits.len() != expected_inits.len() {
            return Err(fail(format!(
                "init_order has {} entries but {} packages have init_func",
                seen_inits.len(),
                expected_inits.len()
            )));
        }

        // 2. Validate global type_defs, globals, funcs, and impl_rules.
        for (idx, (_, td)) in p.type_defs.iter().enumerate() {
            let ctx = format!("type_def {idx}");
            self.validate_type_decl(&td.decl, &ctx)?;
        }

        for (idx, (_, g)) in p.globals.iter().enumerate() {
            let ctx = format!("global {idx}");
            self.check_runtime_ty(&g.ty, &ctx)?;
            self.check_opt_span(g.span, &ctx)?;
        }

        for (idx, (_, lf)) in p.funcs.iter().enumerate() {
            let ctx = format!("func {idx}");
            if let Some(file) = lf.file {
                self.check_file(file, &ctx)?;
            }
            self.validate_func_key(&lf.key, &ctx)?;
            self.validate_mir_function(&lf.body, &ctx)?;
        }

        for (idx, (owner, rule)) in p.impl_rules.iter().enumerate() {
            if owner.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "impl_rule {idx} has out-of-bounds owner {}",
                    owner.raw()
                )));
            }
            let ctx = format!("impl_rule {idx}");
            self.validate_impl_rule(rule, &ctx)?;
        }

        Ok(())
    }

    fn check_contiguous_range(
        range: &std::ops::Range<u32>,
        cursor: &mut u32,
        pkg_name: &baml_base::Name,
        label: &str,
    ) -> Result<(), MirLinkError> {
        if range.start != *cursor || range.start > range.end {
            return Err(fail(format!(
                "package `{pkg_name}` has non-contiguous {label} {range:?} (expected start {cursor})"
            )));
        }
        *cursor = range.end;
        Ok(())
    }

    fn check_file(&self, id: BcuFileId, ctx: &str) -> Result<(), MirLinkError> {
        if id.as_usize() < self.program.files.len() {
            Ok(())
        } else {
            Err(fail(format!(
                "{ctx}: BcuFileId({}) out of bounds (len = {})",
                id.raw(),
                self.program.files.len()
            )))
        }
    }

    fn check_type_def(&self, id: TypeDefId, ctx: &str) -> Result<(), MirLinkError> {
        if id.as_usize() < self.program.type_defs.len() {
            Ok(())
        } else {
            Err(fail(format!(
                "{ctx}: TypeDefId({}) out of bounds (len = {})",
                id.raw(),
                self.program.type_defs.len()
            )))
        }
    }

    fn check_global(&self, id: GlobalId, ctx: &str) -> Result<(), MirLinkError> {
        if id.as_usize() < self.program.globals.len() {
            Ok(())
        } else {
            Err(fail(format!(
                "{ctx}: GlobalId({}) out of bounds (len = {})",
                id.raw(),
                self.program.globals.len()
            )))
        }
    }

    fn check_func(&self, id: FuncId, ctx: &str) -> Result<(), MirLinkError> {
        if id.as_usize() < self.program.funcs.len() {
            Ok(())
        } else {
            Err(fail(format!(
                "{ctx}: FuncId({}) out of bounds (len = {})",
                id.raw(),
                self.program.funcs.len()
            )))
        }
    }

    fn check_opt_span(&self, span: Option<BcuSpan>, ctx: &str) -> Result<(), MirLinkError> {
        if let Some(s) = span {
            self.check_file(s.file, ctx)?;
            if s.start > s.end {
                return Err(fail(format!(
                    "{ctx}: invalid span start {} > end {}",
                    s.start, s.end
                )));
            }
        }
        Ok(())
    }

    fn check_runtime_ty(&self, ty: &RuntimeTy, ctx: &str) -> Result<(), MirLinkError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && id.as_usize() >= self.program.type_defs.len() {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(fail(format!(
                "{ctx}: TypeDefId({}) out of bounds (len = {})",
                id.raw(),
                self.program.type_defs.len()
            )));
        }
        Ok(())
    }

    fn check_realized_ty(&self, ty: &RealizedTy, ctx: &str) -> Result<(), MirLinkError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && id.as_usize() >= self.program.type_defs.len() {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(fail(format!(
                "{ctx}: TypeDefId({}) out of bounds (len = {})",
                id.raw(),
                self.program.type_defs.len()
            )));
        }
        Ok(())
    }

    fn check_template(&self, ty: &TyTemplate, ctx: &str) -> Result<(), MirLinkError> {
        let mut bad = None;
        ty.visit_heads(&mut |&id| {
            if bad.is_none() && id.as_usize() >= self.program.type_defs.len() {
                bad = Some(id);
            }
        });
        if let Some(id) = bad {
            return Err(fail(format!(
                "{ctx}: TypeDefId({}) out of bounds (len = {})",
                id.raw(),
                self.program.type_defs.len()
            )));
        }
        Ok(())
    }

    fn check_runtime_interface(
        &self,
        iface: &RuntimeInterface,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        self.check_type_def(iface.name, ctx)?;
        for arg in &iface.generics {
            self.check_runtime_ty(arg, ctx)?;
        }
        for (_, assoc) in &iface.associated_types {
            self.check_runtime_ty(assoc, ctx)?;
        }
        Ok(())
    }

    fn check_template_interface(
        &self,
        iface: &TyTemplateInterface,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        self.check_type_def(iface.name, ctx)?;
        for arg in &iface.generics {
            self.check_template(arg, ctx)?;
        }
        for (_, assoc) in &iface.associated_types {
            self.check_template(assoc, ctx)?;
        }
        Ok(())
    }

    fn check_bound(&self, bound: &RuntimeInterfaceBound, ctx: &str) -> Result<(), MirLinkError> {
        self.check_type_def(bound.interface, ctx)?;
        for arg in &bound.args {
            self.check_template(arg, ctx)?;
        }
        for (_, assoc) in &bound.assoc {
            self.check_template(assoc, ctx)?;
        }
        Ok(())
    }

    fn check_impl_key(&self, key: &ImplKey, ctx: &str) -> Result<(), MirLinkError> {
        self.check_type_def(key.interface, ctx)?;
        self.check_template(&key.for_ty_pattern, ctx)?;
        for arg in &key.interface_args {
            self.check_template(arg, ctx)?;
        }
        for bounds in &key.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, ctx)?;
            }
        }
        Ok(())
    }

    fn validate_type_decl(&self, decl: &LocalTypeDecl, ctx: &str) -> Result<(), MirLinkError> {
        match decl {
            LocalTypeDecl::Class(c) => {
                for field in &c.fields {
                    self.check_runtime_ty(&field.ty, ctx)?;
                    self.check_template(&field.template, ctx)?;
                }
                for &(_, method_id) in &c.methods {
                    self.check_func(method_id, ctx)?;
                }
                if let Some(cleanup_id) = c.cleanup {
                    self.check_func(cleanup_id, ctx)?;
                }
            }
            LocalTypeDecl::Enum(_) => {}
            LocalTypeDecl::Interface(i) => {
                for (_, bounds) in &i.args {
                    for bound in bounds {
                        self.check_runtime_interface(bound, ctx)?;
                    }
                }
                for req in &i.requires {
                    self.check_runtime_interface(req, ctx)?;
                }
                for (_, assoc_bound) in &i.assoc {
                    if let Some(assoc_bound) = assoc_bound {
                        self.check_runtime_interface(assoc_bound, ctx)?;
                    }
                }
                for field in &i.fields {
                    self.check_runtime_ty(&field.ty, ctx)?;
                }
                for method in &i.methods {
                    for arg in &method.args {
                        self.check_runtime_ty(arg, ctx)?;
                    }
                    for (_, kwarg) in &method.kwargs {
                        self.check_runtime_ty(kwarg, ctx)?;
                    }
                    self.check_runtime_ty(&method.returns, ctx)?;
                    self.check_runtime_ty(&method.errors, ctx)?;
                    if let Some(default_id) = method.default {
                        self.check_func(default_id, ctx)?;
                    }
                }
                if let Some((_, methods)) = &i.structural_default {
                    for (_, default_id) in methods {
                        self.check_func(*default_id, ctx)?;
                    }
                }
            }
            LocalTypeDecl::RecursiveTypeAlias { definition } => {
                self.check_realized_ty(definition, ctx)?;
            }
        }
        Ok(())
    }

    fn validate_func_key(&self, key: &FuncKey, ctx: &str) -> Result<(), MirLinkError> {
        match key {
            FuncKey::Free(wire) => {
                if !wire.slot().is_self() {
                    return Err(fail(format!(
                        "{ctx}: local func Free key has non-self slot {}",
                        wire.slot().0
                    )));
                }
            }
            FuncKey::Method { class, .. } => self.check_type_def(*class, ctx)?,
            FuncKey::InterfaceDefault { interface, .. } => self.check_type_def(*interface, ctx)?,
            FuncKey::ImplMethod { slot, impl_key, .. } => {
                if !slot.is_self() {
                    return Err(fail(format!(
                        "{ctx}: local func ImplMethod key has non-self slot {}",
                        slot.0
                    )));
                }
                self.check_impl_key(impl_key, ctx)?;
            }
            FuncKey::GlobalInit(g) => self.check_global(*g, ctx)?,
            FuncKey::PackageInit | FuncKey::TestInit => {}
        }
        Ok(())
    }

    fn validate_impl_rule(&self, rule: &ImplRule, ctx: &str) -> Result<(), MirLinkError> {
        self.check_type_def(rule.interface, ctx)?;
        self.check_template(&rule.for_ty_pattern, ctx)?;
        for bounds in &rule.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, ctx)?;
            }
        }
        for arg in &rule.interface_args {
            self.check_template(arg, ctx)?;
        }
        for (_, assoc) in &rule.interface_assoc {
            self.check_template(assoc, ctx)?;
        }
        for &(_, func_id) in &rule.methods {
            self.check_func(func_id, ctx)?;
        }
        Ok(())
    }

    fn validate_mir_function(&self, func: &MirFunction, ctx: &str) -> Result<(), MirLinkError> {
        self.check_opt_span(func.span, ctx)?;
        if let Some(sig) = &func.signature {
            self.validate_signature(sig, ctx)?;
        }
        self.validate_inline_scopes(func, ctx)?;

        if let MirFunctionKind::Bytecode(body) = &func.kind {
            self.validate_body(body, func.lambdas.len(), func.inline_scopes.len(), ctx)?;
        }

        for (idx, lambda) in func.lambdas.iter().enumerate() {
            let lambda_ctx = format!("{ctx} lambda[{idx}]");
            self.validate_mir_function(lambda, &lambda_ctx)?;
        }
        Ok(())
    }

    fn validate_signature(&self, sig: &RuntimeSignature, ctx: &str) -> Result<(), MirLinkError> {
        for param_ty in &sig.param_types {
            self.check_template(param_ty, ctx)?;
        }
        self.check_template(&sig.return_type, ctx)?;
        self.check_template(&sig.throws_type, ctx)?;
        for bounds in &sig.generic_param_bounds {
            for bound in bounds {
                self.check_bound(bound, ctx)?;
            }
        }
        Ok(())
    }

    fn validate_inline_scopes(&self, func: &MirFunction, ctx: &str) -> Result<(), MirLinkError> {
        let len = func.inline_scopes.len();
        for (idx, scope) in func.inline_scopes.iter().enumerate() {
            self.validate_inline_callee(&scope.callee, ctx)?;
            self.check_opt_span(scope.call_span, ctx)?;
            if let Some(parent) = scope.parent
                && parent.as_usize() >= len
            {
                return Err(fail(format!(
                    "{ctx}: InlineScopeId({}) out of bounds (len = {len})",
                    parent.0
                )));
            }
            let mut cursor = scope.parent;
            let mut steps = 0;
            while let Some(id) = cursor {
                if id.as_usize() == idx || steps >= len {
                    return Err(fail(format!(
                        "{ctx}: InlineScopeId({idx}) participates in a parent cycle"
                    )));
                }
                steps += 1;
                cursor = func.inline_scopes.get(id.as_usize()).and_then(|s| s.parent);
            }
        }
        Ok(())
    }

    fn validate_inline_callee(&self, callee: &InlineCallee, ctx: &str) -> Result<(), MirLinkError> {
        match callee {
            InlineCallee::Func(id) => self.check_func(*id, ctx),
            InlineCallee::Synthetic { parent, .. } => self.validate_inline_callee(parent, ctx),
        }
    }

    fn validate_body(
        &self,
        body: &MirFunctionBody,
        lambda_count: usize,
        inline_scope_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        let block_count = body.blocks.len();
        let local_count = body.locals.len();
        let capture_count = body.captures.len();

        if block_count > 0 && body.entry.0 >= block_count {
            return Err(fail(format!(
                "{ctx}: entry BlockId({}) out of bounds (len = {block_count})",
                body.entry.0
            )));
        }

        for local in &body.locals {
            self.check_runtime_ty(&local.ty, ctx)?;
            self.check_opt_span(local.span, ctx)?;
            self.check_opt_span(local.scope_span, ctx)?;
        }

        for capture in body.captures.iter().flatten() {
            self.check_runtime_ty(capture, ctx)?;
        }

        for (index, block) in body.blocks.iter().enumerate() {
            if block.id.0 != index {
                return Err(fail(format!(
                    "{ctx}: block at index {index} has mismatched id BlockId({})",
                    block.id.0
                )));
            }
            self.validate_block(
                block,
                block_count,
                local_count,
                capture_count,
                lambda_count,
                inline_scope_count,
                ctx,
            )?;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_block(
        &self,
        block: &BasicBlock,
        block_count: usize,
        local_count: usize,
        capture_count: usize,
        lambda_count: usize,
        inline_scope_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        let check_block = |id: BlockId| -> Result<(), MirLinkError> {
            if id.0 < block_count {
                Ok(())
            } else {
                Err(fail(format!(
                    "{ctx}: BlockId({}) out of bounds (len = {block_count})",
                    id.0
                )))
            }
        };
        let check_local = |id: Local| -> Result<(), MirLinkError> {
            if id.0 < local_count {
                Ok(())
            } else {
                Err(fail(format!(
                    "{ctx}: Local({}) out of bounds (len = {local_count})",
                    id.0
                )))
            }
        };

        self.check_opt_span(block.span, ctx)?;
        self.check_opt_span(block.terminator_span, ctx)?;
        if let Some(unwind) = block.unwind {
            check_block(unwind)?;
        }
        if let Some(handling) = block.handling {
            check_block(handling)?;
        }
        if let Some(landing) = block.landing {
            check_local(landing.error_local)?;
            check_local(landing.context_local)?;
        }
        if let Some(inline_id) = block.inline
            && inline_id.as_usize() >= inline_scope_count
        {
            return Err(fail(format!(
                "{ctx}: InlineScopeId({}) out of bounds (len = {inline_scope_count})",
                inline_id.0
            )));
        }

        for stmt in &block.statements {
            self.check_opt_span(stmt.span, ctx)?;
            match &stmt.kind {
                StatementKind::Assign { destination, value } => {
                    Self::validate_place(destination, local_count, capture_count, ctx)?;
                    self.validate_rvalue(value, local_count, capture_count, lambda_count, ctx)?;
                }
                StatementKind::Drop(place) => {
                    Self::validate_place(place, local_count, capture_count, ctx)?;
                }
                StatementKind::FreshCell { local, .. } => check_local(*local)?,
                StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        self.validate_operand(arg, local_count, capture_count, ctx)?;
                    }
                }
                StatementKind::VirtualFieldStore {
                    iface,
                    receiver,
                    value,
                    ..
                } => {
                    self.check_template_interface(iface, ctx)?;
                    self.validate_operand(receiver, local_count, capture_count, ctx)?;
                    self.validate_operand(value, local_count, capture_count, ctx)?;
                }
                StatementKind::StoreGlobal { global, value } => {
                    self.check_global(*global, ctx)?;
                    self.validate_operand(value, local_count, capture_count, ctx)?;
                }
                StatementKind::Nop => {}
            }
        }

        if let Some(term) = &block.terminator {
            self.validate_terminator(term, block_count, local_count, capture_count, ctx)?;
        }

        Ok(())
    }

    fn validate_terminator(
        &self,
        term: &Terminator,
        block_count: usize,
        local_count: usize,
        capture_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        for succ in term.successors() {
            if succ.0 >= block_count {
                return Err(fail(format!(
                    "{ctx}: terminator successor BlockId({}) out of bounds (len = {block_count})",
                    succ.0
                )));
            }
        }

        match term {
            Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            Terminator::Branch { condition, .. } => {
                self.validate_operand(condition, local_count, capture_count, ctx)?;
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                ..
            } => {
                self.validate_operand(source, local_count, capture_count, ctx)?;
                self.validate_type_test(test, ctx)?;
                if destination.0 >= local_count {
                    return Err(fail(format!(
                        "{ctx}: Local({}) out of bounds (len = {local_count})",
                        destination.0
                    )));
                }
            }
            Terminator::Switch {
                discriminant,
                arms,
                arm_names,
                ..
            } => {
                self.validate_operand(discriminant, local_count, capture_count, ctx)?;
                for &(key, _) in arms {
                    if let SwitchKey::Class(class_id) = key {
                        self.check_type_def(class_id, ctx)?;
                    }
                }
                for (key, _) in arm_names {
                    if let SwitchKey::Class(class_id) = *key {
                        self.check_type_def(class_id, ctx)?;
                    }
                }
            }
            Terminator::Call {
                callee,
                args,
                destination,
                ..
            }
            | Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => {
                self.validate_operand(callee, local_count, capture_count, ctx)?;
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
                Self::validate_place(destination, local_count, capture_count, ctx)?;
            }
            Terminator::VirtualCall {
                iface,
                args,
                destination,
                ..
            } => {
                self.check_template_interface(iface, ctx)?;
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
                Self::validate_place(destination, local_count, capture_count, ctx)?;
            }
            Terminator::Spawn { plan, future, .. } => {
                self.validate_operand(plan, local_count, capture_count, ctx)?;
                Self::validate_place(future, local_count, capture_count, ctx)?;
            }
            Terminator::Await {
                future,
                destination,
                ..
            } => {
                Self::validate_place(future, local_count, capture_count, ctx)?;
                Self::validate_place(destination, local_count, capture_count, ctx)?;
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                ..
            } => {
                if type_args.len() != op.type_arity() {
                    return Err(fail(format!(
                        "{ctx}: HeapCall `{}` expects {} type args, got {}",
                        op.name(),
                        op.type_arity(),
                        type_args.len()
                    )));
                }
                if args.len() != op.value_arity() {
                    return Err(fail(format!(
                        "{ctx}: HeapCall `{}` expects {} value args, got {}",
                        op.name(),
                        op.value_arity(),
                        args.len()
                    )));
                }
                for arg in type_args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
                Self::validate_place(destination, local_count, capture_count, ctx)?;
            }
            Terminator::Throw { value } => {
                self.validate_operand(value, local_count, capture_count, ctx)?;
            }
            Terminator::Rethrow {
                value,
                context: ctx_op,
            } => {
                self.validate_operand(value, local_count, capture_count, ctx)?;
                self.validate_operand(ctx_op, local_count, capture_count, ctx)?;
            }
        }
        Ok(())
    }

    fn validate_rvalue(
        &self,
        rvalue: &Rvalue,
        local_count: usize,
        capture_count: usize,
        lambda_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        match rvalue {
            Rvalue::TraceHookSettings { .. } | Rvalue::Uint8Array(_) | Rvalue::CurrentPackage => {}
            Rvalue::Use(op)
            | Rvalue::Narrow(op)
            | Rvalue::Widen(op)
            | Rvalue::UnaryOp { operand: op, .. }
            | Rvalue::Convert { operand: op, .. }
            | Rvalue::IsTypeTag { operand: op, .. } => {
                self.validate_operand(op, local_count, capture_count, ctx)?;
            }
            Rvalue::IsOmitted(place)
            | Rvalue::Take(place)
            | Rvalue::Discriminant(place)
            | Rvalue::TypeTag(place)
            | Rvalue::Len(place) => {
                Self::validate_place(place, local_count, capture_count, ctx)?;
            }
            Rvalue::BinaryOp { left, right, .. } => {
                self.validate_operand(left, local_count, capture_count, ctx)?;
                self.validate_operand(right, local_count, capture_count, ctx)?;
            }
            Rvalue::ConcatStrings(parts) => {
                for part in parts {
                    self.validate_operand(part, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::Heap { op, args } => {
                if args.len() != op.value_arity() {
                    return Err(fail(format!(
                        "{ctx}: Rvalue::Heap `{}` expects {} value args, got {}",
                        op.name(),
                        op.value_arity(),
                        args.len()
                    )));
                }
                for arg in args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::Array(elem_ty, elems) => {
                self.check_template(elem_ty, ctx)?;
                for elem in elems {
                    self.validate_operand(elem, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                self.check_template(key_ty, ctx)?;
                self.check_template(val_ty, ctx)?;
                for (k, v) in entries {
                    self.validate_operand(k, local_count, capture_count, ctx)?;
                    self.validate_operand(v, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::Aggregate { kind, fields } => {
                match kind {
                    AggregateKind::Array => {}
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    } => {
                        self.check_type_def(*class, ctx)?;
                        for arg in type_arg_templates {
                            self.check_template(arg, ctx)?;
                        }
                    }
                    AggregateKind::Tuple { element_templates } => {
                        for elem in element_templates {
                            self.check_template(elem, ctx)?;
                        }
                    }
                }
                for field in fields {
                    self.validate_operand(field, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::IsType { operand, test } => {
                self.validate_operand(operand, local_count, capture_count, ctx)?;
                self.validate_type_test(test, ctx)?;
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                self.validate_operand(ty, local_count, capture_count, ctx)?;
                self.check_template_interface(bound, ctx)?;
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                if *lambda_idx >= lambda_count {
                    return Err(fail(format!(
                        "{ctx}: lambda_idx {lambda_idx} out of bounds (len = {lambda_count})"
                    )));
                }
                for cap in captures {
                    self.validate_operand(cap, local_count, capture_count, ctx)?;
                }
                for arg in type_arg_templates {
                    self.check_template(arg, ctx)?;
                }
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                self.check_func(*func, ctx)?;
                self.validate_operand(receiver, local_count, capture_count, ctx)?;
                if let BoundFrame::Explicit(templates) = frame {
                    for arg in templates {
                        self.check_template(arg, ctx)?;
                    }
                }
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                receiver,
                type_args,
                ..
            } => {
                self.check_template_interface(iface, ctx)?;
                self.validate_operand(receiver, local_count, capture_count, ctx)?;
                for arg in type_args {
                    self.check_template(arg, ctx)?;
                }
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                type_args,
                ..
            } => {
                self.check_template(self_ty, ctx)?;
                self.check_template_interface(iface, ctx)?;
                for arg in type_args {
                    self.validate_operand(arg, local_count, capture_count, ctx)?;
                }
            }
            Rvalue::VirtualFieldAccess {
                iface, receiver, ..
            } => {
                self.check_template_interface(iface, ctx)?;
                self.validate_operand(receiver, local_count, capture_count, ctx)?;
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                self.check_func(*func, ctx)?;
                for arg in type_arg_templates {
                    self.check_template(arg, ctx)?;
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                self.validate_operand(value, local_count, capture_count, ctx)?;
                for arg in type_arg_templates {
                    self.check_template(arg, ctx)?;
                }
            }
            Rvalue::LoadType {
                template,
                scoped_ty,
            } => {
                self.check_template(template, ctx)?;
                if let Some(ty) = scoped_ty {
                    self.check_runtime_ty(ty, ctx)?;
                }
            }
        }
        Ok(())
    }

    fn validate_type_test(&self, test: &TypeTest, ctx: &str) -> Result<(), MirLinkError> {
        match test {
            TypeTest::Class { class, args } => {
                self.check_type_def(*class, ctx)?;
                for arg in args {
                    self.check_template(arg, ctx)?;
                }
            }
            TypeTest::Enum(enum_id) => self.check_type_def(*enum_id, ctx)?,
            TypeTest::Template(template) => self.check_template(template, ctx)?,
        }
        Ok(())
    }

    fn validate_operand(
        &self,
        operand: &Operand,
        local_count: usize,
        capture_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                Self::validate_place(place, local_count, capture_count, ctx)
            }
            Operand::Constant(constant) => self.validate_constant(constant, ctx),
        }
    }

    fn validate_constant(&self, constant: &Constant, ctx: &str) -> Result<(), MirLinkError> {
        match constant {
            Constant::Int(_)
            | Constant::Bigint(_)
            | Constant::Float(_)
            | Constant::String(_)
            | Constant::Bool(_)
            | Constant::Null
            | Constant::OmittedArg => Ok(()),
            Constant::Function(func_id) => {
                self.check_func(*func_id, ctx)?;
                if matches!(self.program.func(*func_id).1.key, FuncKey::GlobalInit(_)) {
                    return Err(fail(format!(
                        "{ctx}: Constant::Function(FuncId({})) must not reference a GlobalInit",
                        func_id.raw()
                    )));
                }
                Ok(())
            }
            Constant::GlobalInitializer(func_id) => {
                self.check_func(*func_id, ctx)?;
                if !matches!(self.program.func(*func_id).1.key, FuncKey::GlobalInit(_)) {
                    return Err(fail(format!(
                        "{ctx}: Constant::GlobalInitializer(FuncId({})) must reference a GlobalInit",
                        func_id.raw()
                    )));
                }
                Ok(())
            }
            Constant::GlobalItem(global_id) => self.check_global(*global_id, ctx),
            Constant::GenericFunction { func, type_args } => {
                self.check_func(*func, ctx)?;
                for arg in type_args {
                    self.check_realized_ty(arg, ctx)?;
                }
                Ok(())
            }
            Constant::EnumVariant { enum_ref, .. } => self.check_type_def(*enum_ref, ctx),
        }
    }

    fn validate_place(
        place: &Place,
        local_count: usize,
        capture_count: usize,
        ctx: &str,
    ) -> Result<(), MirLinkError> {
        match place {
            Place::Local(local) => {
                if local.0 >= local_count {
                    return Err(fail(format!(
                        "{ctx}: Local({}) out of bounds (len = {local_count})",
                        local.0
                    )));
                }
            }
            Place::Field { base, .. } => {
                Self::validate_place(base, local_count, capture_count, ctx)?;
            }
            Place::Index { base, index, .. } => {
                Self::validate_place(base, local_count, capture_count, ctx)?;
                if index.0 >= local_count {
                    return Err(fail(format!(
                        "{ctx}: Local({}) out of bounds (len = {local_count})",
                        index.0
                    )));
                }
            }
            Place::Capture(idx) => {
                if *idx >= capture_count {
                    return Err(fail(format!(
                        "{ctx}: Capture({idx}) out of bounds (len = {capture_count})"
                    )));
                }
            }
            Place::Deref(CellId::Local(local)) => {
                if local.0 >= local_count {
                    return Err(fail(format!(
                        "{ctx}: Local({}) out of bounds (len = {local_count})",
                        local.0
                    )));
                }
            }
            Place::Deref(CellId::Capture(idx)) => {
                if *idx >= capture_count {
                    return Err(fail(format!(
                        "{ctx}: Capture({idx}) out of bounds (len = {capture_count})"
                    )));
                }
            }
        }
        Ok(())
    }
}
