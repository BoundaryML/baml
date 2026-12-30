//! Bridge3 v1 ref-based handle codegen for Go (`*FooRef`, `FooInput`,
//! sealed `<Union>Ref`, Option B `<Union>Input`, `BeginRef` calls, S7
//! `*Ref` callbacks, S8 closures & `*FutureRef`, S10 `*ThrownError[*FooRef]`).

use std::{collections::BTreeSet, fmt::Write as _};

use baml_base::Name as BaseName;
use baml_sdkgen_types::{ClassCrossing, Name, Symbol, Ty, describe_name};

use crate::{
    GeneratedFunction, function_returns_only_error,
    names::{BamlFqn, GoNameKind, GoVisibility},
    native::{
        FuncOut, LIB, NATIVE, NativeRenderer, Place, SiteRoot, collapses, collides_with_ref_method,
        readable_locals, supported, upper_camel,
    },
    render_go_doc_comment,
    rendering::GeneratorIdent,
    types::{GoCallbackReturn, GoFunctionKey, GoLiteral, GoTy, GoUnionKey, literal_surface},
};

impl<'a> NativeRenderer<'a> {
    /// Whether `name` gets a generated `*FooRef` and `FooInput` surface in Bridge3 v1.
    pub(crate) fn bridge3_class_has_ref(&self, name: &Name, renderable: &BTreeSet<Name>) -> bool {
        if !renderable.contains(name) {
            return false;
        }
        let Some(Symbol::Class(class)) = self.pool.get(name) else {
            return false;
        };
        if class.crossing != ClassCrossing::Fields || !class.generic_params.is_empty() {
            return false;
        }
        let mut visiting = BTreeSet::new();
        supported(
            &GoTy::Class(name.clone(), Box::new([])),
            self.pool,
            self.projection,
            &mut visiting,
        )
        .is_ok()
    }

    fn bridge3_class_has_ref_ty(&self, name: &Name) -> bool {
        let Some(Symbol::Class(class)) = self.pool.get(name) else {
            return false;
        };
        if class.crossing != ClassCrossing::Fields || !class.generic_params.is_empty() {
            return false;
        }
        let mut visiting = BTreeSet::new();
        supported(
            &GoTy::Class(name.clone(), Box::new([])),
            self.pool,
            self.projection,
            &mut visiting,
        )
        .is_ok()
    }

    /// Whether `name` gets a codec-carrying generic `*BoxRef[Ref, In, Snap]` surface (PR #2).
    pub(crate) fn bridge3_class_has_generic_ref(
        &self,
        name: &Name,
        renderable: &BTreeSet<Name>,
    ) -> bool {
        renderable.contains(name) && self.bridge3_class_has_generic_ref_ty(name)
    }

    fn bridge3_class_has_generic_ref_ty(&self, name: &Name) -> bool {
        let Some(Symbol::Class(class)) = self.pool.get(name) else {
            return false;
        };
        if class.crossing != ClassCrossing::Fields || class.generic_params.len() != 1 {
            return false;
        }
        let tv = GoTy::TypeVar(class.generic_params[0].clone());
        let mut visiting = BTreeSet::new();
        if supported(
            &GoTy::Class(name.clone(), Box::new([tv.clone()])),
            self.pool,
            self.projection,
            &mut visiting,
        )
        .is_err()
        {
            return false;
        }
        class.properties.iter().all(|prop| {
            let fty = self.projection.project(&prop.ty);
            if fty == tv {
                true
            } else if matches!(&fty, GoTy::Class(n, _) if n == name) {
                false
            } else {
                self.bridge3_ty_supported(&fty)
            }
        })
    }

    /// Whether `name` is a non-generic interface eligible for a live `*<Iface>Ref` surface (PR #2).
    pub(crate) fn bridge3_iface_has_ref(&self, name: &Name) -> bool {
        let Some(Symbol::Interface(iface)) = self.pool.get(name) else {
            return false;
        };
        iface.generic_params.is_empty() && iface.associated_types.is_empty()
    }

    /// Whether a `TypedUnion` gets a sealed `<Union>Ref` + Option B `<Union>Input` surface.
    pub(crate) fn bridge3_union_has_ref(&self, key: &GoUnionKey) -> bool {
        if collapses(key.members()) {
            return false;
        }
        let mut has_ref = false;
        for m in key.members() {
            if !self.bridge3_ty_supported(m) {
                return false;
            }
            if self.bridge3_ty_is_ref_bearing(m) {
                has_ref = true;
            }
        }
        has_ref
    }

    fn bridge3_ty_is_ref_bearing(&self, ty: &GoTy) -> bool {
        match ty {
            GoTy::String | GoTy::Uint8Array | GoTy::Bigint | GoTy::List(_) | GoTy::Map { .. } => {
                true
            }
            GoTy::Tuple(_) | GoTy::Future { .. } | GoTy::Function(_) => true,
            GoTy::Class(name, args) => {
                (args.is_empty() && self.bridge3_class_has_ref_ty(name))
                    || (args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name))
            }
            GoTy::Interface(name) => self.bridge3_iface_has_ref(name),
            GoTy::Optional(inner) => self.bridge3_ty_is_ref_bearing(inner),
            GoTy::TypedUnion(key) => key
                .members()
                .iter()
                .any(|m| self.bridge3_ty_is_ref_bearing(m)),
            _ => false,
        }
    }

    /// Whether `ty` is supported on the Bridge3 `BeginRef` surface.
    pub(crate) fn bridge3_ty_supported(&self, ty: &GoTy) -> bool {
        match ty {
            GoTy::Int
            | GoTy::Float
            | GoTy::Bool
            | GoTy::Null
            | GoTy::String
            | GoTy::Uint8Array
            | GoTy::Bigint
            | GoTy::Literal(_)
            | GoTy::Enum(_)
            | GoTy::EnumVariant(..) => true,
            GoTy::Class(name, args) => {
                (args.is_empty() && self.bridge3_class_has_ref_ty(name))
                    || (args.len() == 1
                        && self.bridge3_class_has_generic_ref_ty(name)
                        && self.bridge3_ty_supported(&args[0]))
            }
            GoTy::Interface(name) => self.bridge3_iface_has_ref(name),
            GoTy::Opaque(_, args) => args.is_empty(),
            GoTy::List(inner) | GoTy::Optional(inner) => self.bridge3_ty_supported(inner),
            GoTy::Map { key, value } => {
                matches!(key.as_ref(), GoTy::String | GoTy::Enum(_))
                    && self.bridge3_ty_supported(value)
            }
            GoTy::Tuple(key) => {
                key.is_named() && key.slots().iter().all(|s| self.bridge3_ty_supported(s))
            }
            GoTy::Future { value } => self.bridge3_ty_supported(value),
            GoTy::TypedUnion(key) => {
                !collapses(key.members())
                    && key.members().iter().all(|m| self.bridge3_ty_supported(m))
            }
            GoTy::Function(key) => {
                !key.has_optional_params()
                    && key
                        .required_params()
                        .all(|p| self.bridge3_ty_supported(p.ty()))
                    && key.ret().is_none_or(|r| self.bridge3_ty_supported(r))
                    && key
                        .throws()
                        .thrown()
                        .is_none_or(|t| self.bridge3_ty_supported(t))
            }
            _ => false,
        }
    }

    /// Whether `routed` should be rendered on the Bridge3 `BeginRef` surface.
    pub(crate) fn can_use_bridge3_function(&self, routed: &GeneratedFunction<'_>) -> bool {
        let function = routed.function;
        if routed.method_helper
            || routed.implements.is_some()
            || !function.generic_params.is_empty()
        {
            return false;
        }
        if let Some(owner) = routed.owner_name {
            if let Symbol::Class(class) = &self.pool[owner] {
                if !class.generic_params.is_empty() || class.crossing != ClassCrossing::Fields {
                    return false;
                }
            }
        }
        if let Some(receiver) = &routed.receiver {
            let rty = self.projection.project(&receiver.ty());
            if !self.bridge3_ty_supported(&rty) {
                return false;
            }
        }
        for arg in &function.arguments {
            let ty = self.projection.project(&arg.ty);
            if !self.bridge3_ty_supported(&ty) {
                return false;
            }
        }
        if !matches!(function.return_type, Ty::Never) && !function.return_type.is_unit() {
            let rty = self.projection.project(&function.return_type);
            if !self.bridge3_ty_supported(&rty) {
                return false;
            }
        }
        true
    }

    // ------------------------------------------------------------ surface types

    fn ref_is_nillable(&self, ty: &GoTy) -> bool {
        match ty {
            GoTy::String
            | GoTy::Uint8Array
            | GoTy::Bigint
            | GoTy::List(_)
            | GoTy::Map { .. }
            | GoTy::Tuple(_)
            | GoTy::Future { .. }
            | GoTy::Function(_) => true,
            GoTy::Class(name, args) => {
                (args.is_empty() && self.bridge3_class_has_ref_ty(name))
                    || (args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name))
            }
            GoTy::Interface(name) => self.bridge3_iface_has_ref(name),
            GoTy::TypedUnion(key) => self.bridge3_union_has_ref(key),
            GoTy::Optional(_) => true,
            _ => false,
        }
    }

    fn input_is_nillable(&self, ty: &GoTy) -> bool {
        match ty {
            GoTy::String
            | GoTy::Uint8Array
            | GoTy::Bigint
            | GoTy::List(_)
            | GoTy::Map { .. }
            | GoTy::Future { .. }
            | GoTy::Function(_) => true,
            GoTy::Class(name, args) => {
                (args.is_empty() && self.bridge3_class_has_ref_ty(name))
                    || (args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name))
            }
            GoTy::Interface(name) => self.bridge3_iface_has_ref(name),
            GoTy::Optional(_) => true,
            _ => false,
        }
    }

    fn qual_class(&mut self, name: &Name) -> String {
        let target = self.packages.get(name.package());
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
        self.names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::Class,
                GoVisibility::Exported,
            )
            .identifier(&self.current_go)
            .to_string()
    }

    fn qual_iface(&mut self, name: &Name) -> String {
        let target = self.packages.get(name.package());
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
        let view = self
            .names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::InterfaceView,
                GoVisibility::Exported,
            )
            .identifier(&self.current_go)
            .to_string();
        view.strip_suffix("View").unwrap_or(&view).to_string()
    }

    fn qual_pkg_prefix(&mut self, pkg: &BaseName) -> String {
        let target = self.packages.get(pkg);
        if target.go_name() == &self.current_go {
            String::new()
        } else {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
            format!("{}.", target.go_name().as_str())
        }
    }

    fn qual_union(&mut self, owner: &BaseName, key: &GoUnionKey) -> String {
        let target = self.packages.get(owner);
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
        self.names
            .union(owner, key)
            .type_name()
            .identifier(&self.current_go)
            .to_string()
    }

    fn qual_union_ref_name(&mut self, owner: &BaseName, key: &GoUnionKey) -> String {
        let union_go = self.qual_union(owner, key);
        let candidate = format!("{union_go}Ref");
        let union_names = self.names.union(owner, key);
        let collides = key.members().iter().any(|m| {
            union_names
                .arm(m)
                .wrapper()
                .identifier(&self.current_go)
                .to_string()
                == candidate
        });
        if collides {
            format!("{union_go}HandleRef")
        } else {
            candidate
        }
    }

    fn unq_union_ref_name(&self, owner: &BaseName, key: &GoUnionKey) -> String {
        let union_names = self.names.union(owner, key);
        let union_unq = union_names
            .type_name()
            .identifier(&self.current_go)
            .to_string();
        let union_unq = union_unq
            .rsplit('.')
            .next()
            .unwrap_or(&union_unq)
            .to_string();
        let candidate = format!("{union_unq}Ref");
        let collides = key.members().iter().any(|m| {
            let w = union_names
                .arm(m)
                .wrapper()
                .identifier(&self.current_go)
                .to_string();
            w.rsplit('.').next().unwrap_or(&w) == candidate
        });
        if collides {
            format!("{union_unq}HandleRef")
        } else {
            candidate
        }
    }

    /// `Ref(T)` Go type (returned from BAML calls, `*Ref` getters, collections, callbacks).
    pub(crate) fn bridge3_ref_go_type(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        match ty {
            GoTy::String => {
                self.lib_import();
                format!("*{LIB}.StringRef")
            }
            GoTy::Uint8Array => {
                self.lib_import();
                format!("*{LIB}.BytesRef")
            }
            GoTy::Bigint => {
                self.lib_import();
                format!("*{LIB}.BigIntRef")
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                format!("*{}Ref", self.qual_class(name))
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let r = self.bridge3_ref_go_type(&args[0], owner);
                let i = self.bridge3_input_go_type(&args[0], owner);
                let s = self.go_type(&args[0], owner);
                format!("*{}Ref[{r}, {i}, {s}]", self.qual_class(name))
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                format!("*{}Ref", self.qual_iface(name))
            }
            GoTy::List(inner) => {
                self.lib_import();
                let r = self.bridge3_ref_go_type(inner, owner);
                let i = self.bridge3_input_go_type(inner, owner);
                let s = self.go_type(inner, owner);
                format!("*{LIB}.ListRef[{r}, {i}, {s}]")
            }
            GoTy::Map { key, value } => {
                self.lib_import();
                let k = self.go_type(key, owner);
                let r = self.bridge3_ref_go_type(value, owner);
                let i = self.bridge3_input_go_type(value, owner);
                let s = self.go_type(value, owner);
                format!("*{LIB}.MapRef[{k}, {r}, {i}, {s}]")
            }
            GoTy::Tuple(key) => {
                self.lib_import();
                let slots = key.slots();
                if slots.len() == 2 {
                    let r0 = self.bridge3_ref_go_type(&slots[0], owner);
                    let r1 = self.bridge3_ref_go_type(&slots[1], owner);
                    let s0 = self.go_type(&slots[0], owner);
                    let s1 = self.go_type(&slots[1], owner);
                    format!("*{LIB}.Tuple2Ref[{r0}, {r1}, {s0}, {s1}]")
                } else {
                    format!("*{LIB}.TupleRef")
                }
            }
            GoTy::Future { value } => {
                self.lib_import();
                let r = self.bridge3_ref_go_type(value, owner);
                format!("*{LIB}.FutureRef[{r}]")
            }
            GoTy::Optional(inner) => {
                let inner_ref = self.bridge3_ref_go_type(inner, owner);
                if self.ref_is_nillable(inner) {
                    inner_ref
                } else {
                    format!("*{inner_ref}")
                }
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                self.qual_union_ref_name(owner, key)
            }
            GoTy::Function(key) => self.bridge3_returned_fn_go_type(key, owner),
            _ => self.go_type(ty, owner),
        }
    }

    /// `Input(T)` Go type (accepted by BAML calls, `*Ref` constructors/setters, containers).
    pub(crate) fn bridge3_input_go_type(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        match ty {
            GoTy::String => {
                self.lib_import();
                format!("{LIB}.StringInput")
            }
            GoTy::Uint8Array => {
                self.lib_import();
                format!("{LIB}.BytesInput")
            }
            GoTy::Bigint => {
                self.lib_import();
                format!("{LIB}.BigIntInput")
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                format!("{}Input", self.qual_class(name))
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let r = self.bridge3_ref_go_type(&args[0], owner);
                let i = self.bridge3_input_go_type(&args[0], owner);
                let s = self.go_type(&args[0], owner);
                format!("{}Input[{r}, {i}, {s}]", self.qual_class(name))
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                format!("{}Input", self.qual_iface(name))
            }
            GoTy::List(inner) => {
                self.lib_import();
                let i = self.bridge3_input_go_type(inner, owner);
                format!("{LIB}.ListInput[{i}]")
            }
            GoTy::Map { key, value } => {
                self.lib_import();
                let k = self.go_type(key, owner);
                let i = self.bridge3_input_go_type(value, owner);
                format!("{LIB}.MapInput[{k}, {i}]")
            }
            GoTy::Future { value } => {
                self.lib_import();
                let r = self.bridge3_ref_go_type(value, owner);
                format!("*{LIB}.FutureRef[{r}]")
            }
            GoTy::Optional(inner) => {
                let inner_in = self.bridge3_input_go_type(inner, owner);
                if self.input_is_nillable(inner) {
                    inner_in
                } else {
                    format!("*{inner_in}")
                }
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                format!("{}Input", self.qual_union(owner, key))
            }
            GoTy::Function(key) => self.bridge3_callback_go_type(key, owner),
            _ => self.go_type(ty, owner),
        }
    }

    /// S7 host callback Go function type: receives `Ref(param)`, returns `Input(ret)`.
    fn bridge3_callback_go_type(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let mut params = vec!["context.Context".to_string()];
        for p in key.required_params() {
            params.push(self.bridge3_ref_go_type(p.ty(), owner));
        }
        let mut returns = Vec::new();
        if let Some(ret) = key.ret() {
            returns.push(self.bridge3_input_go_type(ret, owner));
        }
        if key.throws().returns_error() {
            returns.push("error".to_string());
        }
        match returns.len() {
            0 => format!("func({})", params.join(", ")),
            1 => format!("func({}) {}", params.join(", "), returns[0]),
            _ => format!("func({}) ({})", params.join(", "), returns.join(", ")),
        }
    }

    /// S8 returned BAML closure Go function type: takes `Input(param)`, returns `(Ref(ret), error)`.
    fn bridge3_returned_fn_go_type(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        self.runtime_import();
        let mut params = vec!["context.Context".to_string()];
        for p in key.required_params() {
            params.push(self.bridge3_input_go_type(p.ty(), owner));
        }
        params.push("...baml_go.CallOption".to_string());
        match key.ret() {
            Some(ret) => {
                let r = self.bridge3_ref_go_type(ret, owner);
                format!("func({}) ({r}, error)", params.join(", "))
            }
            None => format!("func({}) error", params.join(", ")),
        }
    }

    // ------------------------------------------------------------ per-package refs & unions

    /// Emits `*FooRef`, `FooInput`, `<Union>Ref`, `<Union>Input`, alias forwards,
    /// and root Bridge3 exports across all generated packages.
    pub(crate) fn render_bridge3_refs(&mut self, renderable: &BTreeSet<Name>) {
        let packages: Vec<BaseName> = self
            .packages
            .iter()
            .map(|p| p.baml_name().clone())
            .collect();

        for pkg in &packages {
            let mut class_names: Vec<Name> = self
                .pool
                .iter()
                .filter(|(name, _)| {
                    name.package() == pkg && self.bridge3_class_has_ref(name, renderable)
                })
                .map(|(name, _)| name.clone())
                .collect();
            class_names.sort();

            let mut generic_class_names: Vec<Name> = self
                .pool
                .iter()
                .filter(|(name, _)| {
                    name.package() == pkg && self.bridge3_class_has_generic_ref(name, renderable)
                })
                .map(|(name, _)| name.clone())
                .collect();
            generic_class_names.sort();

            let mut iface_names: Vec<Name> = self
                .pool
                .iter()
                .filter(|(name, _)| name.package() == pkg && self.bridge3_iface_has_ref(name))
                .map(|(name, _)| name.clone())
                .collect();
            iface_names.sort();

            let union_keys: Vec<GoUnionKey> = self
                .projection
                .typed_unions_in(pkg)
                .filter(|key| self.bridge3_union_has_ref(key))
                .cloned()
                .collect();

            if class_names.is_empty()
                && generic_class_names.is_empty()
                && iface_names.is_empty()
                && union_keys.is_empty()
                && pkg != &self.root_baml
            {
                continue;
            }

            self.enter_package(pkg);
            self.lib_import();
            self.native_import();
            self.runtime_import();

            for name in &class_names {
                self.render_bridge3_class(name);
            }
            for name in &generic_class_names {
                self.render_bridge3_generic_class(name);
            }
            for name in &iface_names {
                self.render_bridge3_interface(name, renderable);
            }
            for key in &union_keys {
                self.render_bridge3_union(pkg, key);
            }
            self.render_bridge3_union_aliases(pkg, &union_keys);

            if pkg == &self.root_baml {
                self.render_bridge3_root_exports();
            }
        }
    }

    fn render_bridge3_class(&mut self, name: &Name) {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let owner = name.package().clone();
        let slot = self.type_slot(name);
        let go_name = self.qual_class(name);
        let ref_name = format!("{go_name}Ref");
        let input_name = format!("{go_name}Input");
        let encoder = self.class_encoder(name);
        let decoder = self.class_decoder(name);
        let fields = self.class_fields(name);

        // Register *FooRef decoder & *ThrownError[*FooRef] wrapper in init().
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterRefDecoder({slot}, func(h *{LIB}.Handle) any {{ return BAMLWrap{ref_name}(h) }}, {LIB}.MakeThrownError[*{ref_name}])"
        );

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// {ref_name} is a live handle to a {go_name} instance on the BAML heap.\n\
             type {ref_name} struct {{\n\
             \t{LIB}.ObjectHandle\n\
             }}\n\n\
             // {input_name} accepts either a plain {go_name} struct or a live *{ref_name}.\n\
             type {input_name} interface {{\n\
             \tbaml{input_name}()\n\
             \tBAMLEncode{go_name}Arg(w *{LIB}.Writer, d int)\n\
             \tBAMLEncode{go_name}Mixed(w *{LIB}.Writer, d int)\n\
             \tBAMLEncode{go_name}Any(w *{LIB}.Writer, d int)\n\
             }}\n"
        );

        // BAMLWrapFooRef / BAMLDecodeFooRef / BAMLDecodeFooSnapshot / BAMLDecodeFooSnapshotAny
        let _ = writeln!(
            out,
            "func BAMLWrap{ref_name}(h *{LIB}.Handle) *{ref_name} {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{ref_name} {{\n\
             \t\treturn &{ref_name}{{ObjectHandle: {LIB}.NewObjectHandle({NATIVE}.Program, h)}}\n\
             \t}})\n\
             }}\n\n\
             func BAMLDecode{ref_name}(r *{LIB}.Reader, _ int) *{ref_name} {{\n\
             \th := r.ReadRefHandle({LIB}.HandleKindInstance, {slot})\n\
             \tif r.Err() != nil || h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h)\n\
             }}\n\n\
             func BAMLDecode{go_name}Snapshot(r *{LIB}.Reader, d int) {go_name} {{\n\
             \treturn {decoder}(r, d)\n\
             }}\n\n\
             func BAMLDecode{go_name}SnapshotAny(r *{LIB}.Reader, d int) (v {go_name}) {{\n\
             \tif r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !r.TypeID({slot}) {{\n\
             \t\treturn v\n\
             \t}}\n\
             \treturn {decoder}(r, d+1)\n\
             }}\n"
        );

        // Plain struct Foo implements FooInput.
        let mut mixed_fields_from_val = String::new();
        for (baml, go_field, fty, pointer) in &fields {
            let val_expr = if *pointer {
                let _ = writeln!(
                    mixed_fields_from_val,
                    "\tif v.{go_field} == nil {{\n\t\tw.Failf(\"required field {baml} of {} is nil\")\n\t\treturn\n\t}}",
                    describe_name(name)
                );
                format!("*v.{go_field}")
            } else {
                format!("v.{go_field}")
            };
            mixed_fields_from_val
                .push_str(&self.encode_value_as_mixed(fty, &owner, &val_expr, "w", "d+1", 1));
        }
        let _ = writeln!(
            out,
            "func ({go_name}) baml{input_name}() {{}}\n\n\
             func (v {go_name}) BAMLEncode{go_name}Arg(w *{LIB}.Writer, d int) {{\n\
             \tw.ArgMode({LIB}.ArgPresent)\n\
             \t{encoder}(w, v, d)\n\
             }}\n\n\
             func (v {go_name}) BAMLEncode{go_name}Mixed(w *{LIB}.Writer, d int) {{\n\
             \tw.MixedInline()\n\
             {mixed_fields_from_val}}}\n\n\
             func (v {go_name}) BAMLEncode{go_name}Any(w *{LIB}.Writer, d int) {{\n\
             \tw.U8({LIB}.TagInstance)\n\
             \tw.U32({NATIVE}.Program.TypeID({slot}))\n\
             \t{encoder}(w, v, d+1)\n\
             }}\n"
        );

        // *FooRef implements FooInput.
        let _ = writeln!(
            out,
            "func (*{ref_name}) baml{input_name}() {{}}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Arg(w *{LIB}.Writer, _ int) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.ArgMode({LIB}.ArgHandle)\n\
             \tw.Handle(r.Handle())\n\
             }}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Mixed(w *{LIB}.Writer, _ int) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.MixedHandle(r.Handle())\n\
             }}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Any(w *{LIB}.Writer, _ int) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.RefHandle(r.Handle(), {LIB}.HandleKindInstance, {NATIVE}.Program.TypeID({slot}))\n\
             }}\n"
        );

        // Constructor NewFooRef(ctx, fields...)
        let all_fields_b3 = fields
            .iter()
            .all(|(_, _, fty, _)| self.bridge3_ty_supported(fty));
        if all_fields_b3 {
            let mut ctor_params = vec!["ctx context.Context".to_string()];
            let mut ctor_body = String::new();
            for (idx, (_, go_field, fty, _)) in fields.iter().enumerate() {
                let pname = format!("arg{idx}_{}", go_field.to_lowercase());
                let pty = self.bridge3_input_go_type(fty, &owner);
                ctor_params.push(format!("{pname} {pty}"));
                ctor_body.push_str(&self.encode_input_as_mixed(fty, &owner, &pname, "w", "0", 2));
            }
            let _ = writeln!(
                out,
                "// New{ref_name} allocates a live {go_name} on the BAML heap.\n\
                 func New{ref_name}({}) (*{ref_name}, error) {{\n\
                 \th, err := {LIB}.AllocClass(ctx, {NATIVE}.Program, {slot}, func(w *{LIB}.Writer) {{\n\
                 {ctor_body}\t}})\n\
                 \tif err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \treturn BAMLWrap{ref_name}(h), nil\n\
                 }}\n",
                ctor_params.join(", ")
            );
        }

        // FooRefFromValue(ctx, v Foo)
        let _ = writeln!(
            out,
            "// {ref_name}FromValue allocates a live {go_name} on the BAML heap from a plain {go_name}.\n\
             func {ref_name}FromValue(ctx context.Context, v {go_name}) (*{ref_name}, error) {{\n\
             \th, err := {LIB}.AllocClass(ctx, {NATIVE}.Program, {slot}, func(w *{LIB}.Writer) {{\n\
             \t\td := 0\n\
             \t\t_ = d\n\
             {mixed_fields_from_val}\t}})\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h), nil\n\
             }}\n"
        );

        // Snapshot, Downgrade, Equal, BAMLTypeID
        let _ = writeln!(
            out,
            "// Snapshot eagerly copies this live {go_name} into a plain Go {go_name} struct.\n\
             func (r *{ref_name}) Snapshot(ctx context.Context) ({go_name}, error) {{\n\
             \treturn {LIB}.SnapshotClass(ctx, r.Program(), r.Handle(), {slot}, {decoder})\n\
             }}\n\n\
             // Downgrade returns a non-owning weak reference to this live {go_name}.\n\
             func (r *{ref_name}) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{ref_name}], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn {LIB}.NewWeakRef(wh, BAMLWrap{ref_name}), nil\n\
             }}\n\n\
             // Equal reports whether r and other refer to the same live {go_name} object.\n\
             func (r *{ref_name}) Equal(other *{ref_name}) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.ObjectHandle.Equal(&other.ObjectHandle)\n\
             }}\n\n\
             // BAMLTypeID returns the loaded library's runtime type id for {go_name}.\n\
             func (*{ref_name}) BAMLTypeID() uint32 {{ return {NATIVE}.Program.TypeID({slot}) }}\n"
        );

        // Field getters & setters
        for (idx, (_, go_field, fty, _)) in fields.iter().enumerate() {
            if !self.bridge3_ty_supported(fty) {
                continue;
            }
            let getter = if collides_with_ref_method(go_field) {
                format!("{go_field}Field")
            } else {
                go_field.clone()
            };
            let setter = format!("Set{go_field}");
            let ref_ty = self.bridge3_ref_go_type(fty, &owner);
            let in_ty = self.bridge3_input_go_type(fty, &owner);
            let dec_expr = self.decode_ref_any_expr(fty, &owner, "rd", "d");
            let enc_stmt = self.encode_input_as_mixed(fty, &owner, "val", "w", "0", 2);

            let _ = writeln!(
                out,
                "func (r *{ref_name}) {getter}(ctx context.Context) ({ref_ty}, error) {{\n\
                 \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(rd *{LIB}.Reader, d int) {ref_ty} {{\n\
                 \t\treturn {dec_expr}\n\
                 \t}})\n\
                 }}\n\n\
                 func (r *{ref_name}) {setter}(ctx context.Context, val {in_ty}) error {{\n\
                 \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                 {enc_stmt}\t}})\n\
                 }}\n"
            );
        }

        // ElemOps helper for using *{ref_name} as a generic class handle type argument.
        let _ = writeln!(
            out,
            "// {ref_name}Ops returns {LIB}.ElemOps for using *{ref_name} as a generic class handle type argument.\n\
             func {ref_name}Ops() {LIB}.ElemOps[*{ref_name}, {input_name}, {go_name}] {{\n\
             \treturn {LIB}.ElemOps[*{ref_name}, {input_name}, {go_name}]{{\n\
             \t\tDecodeRef:  BAMLDecode{ref_name},\n\
             \t\tEncodeIn: func(w *{LIB}.Writer, v {input_name}, d int) {{\n\
             \t\t\tif v == nil {{\n\
             \t\t\t\tw.Failf(\"nil {input_name}\")\n\
             \t\t\t\treturn\n\
             \t\t\t}}\n\
             \t\t\tv.BAMLEncode{go_name}Mixed(w, d)\n\
             \t\t}},\n\
             \t\tEncodeSnap: func(w *{LIB}.Writer, v {go_name}, d int) {{ v.BAMLEncode{go_name}Mixed(w, d) }},\n\
             \t\tDecodeSnap: BAMLDecode{go_name}SnapshotAny,\n\
             \t\tTypeDesc: func(p *{LIB}.Program) (string, error) {{ return {LIB}.ClassTypeDesc(p, {slot}) }},\n\
             \t}}\n\
             }}\n"
        );

        self.helpers.push_str(&out);
    }

    fn render_bridge3_generic_class(&mut self, name: &Name) {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let owner = name.package().clone();
        let slot = self.type_slot(name);
        let go_name = self.qual_class(name);
        let ref_name = format!("{go_name}Ref");
        let input_name = format!("{go_name}Input");
        let fields = self.class_fields(name);
        let Symbol::Class(class) = &self.pool[name] else {
            return;
        };
        let tv = GoTy::TypeVar(class.generic_params[0].clone());

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// {ref_name} is a codec-carrying invariant live handle to a generic {go_name}[T] instance on the BAML heap.\n\
             type {ref_name}[Ref, In, Snap any] struct {{\n\
             \t{LIB}.ObjectHandle\n\
             \tops {LIB}.ElemOps[Ref, In, Snap]\n\
             }}\n\n\
             // {input_name} accepts either a live *{ref_name}[Ref, In, Snap] or a plain {go_name}[Snap] (via {go_name}Val).\n\
             type {input_name}[Ref, In, Snap any] interface {{\n\
             \tbaml{input_name}()\n\
             \tBAMLEncode{go_name}Arg(w *{LIB}.Writer, d int, ops {LIB}.ElemOps[Ref, In, Snap])\n\
             \tBAMLEncode{go_name}Mixed(w *{LIB}.Writer, d int, ops {LIB}.ElemOps[Ref, In, Snap])\n\
             \tBAMLEncode{go_name}Any(w *{LIB}.Writer, d int, ops {LIB}.ElemOps[Ref, In, Snap])\n\
             }}\n\n\
             func BAMLWrap{ref_name}[Ref, In, Snap any](h *{LIB}.Handle, ops {LIB}.ElemOps[Ref, In, Snap]) *{ref_name}[Ref, In, Snap] {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{ref_name}[Ref, In, Snap] {{\n\
             \t\treturn &{ref_name}[Ref, In, Snap]{{ObjectHandle: {LIB}.NewObjectHandle({NATIVE}.Program, h), ops: ops}}\n\
             \t}})\n\
             }}\n\n\
             func BAMLDecode{ref_name}[Ref, In, Snap any](r *{LIB}.Reader, ops {LIB}.ElemOps[Ref, In, Snap]) *{ref_name}[Ref, In, Snap] {{\n\
             \th := r.ReadRefHandle({LIB}.HandleKindInstance, {slot})\n\
             \tif r.Err() != nil || h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h, ops)\n\
             }}\n"
        );

        // *BoxRef implements BoxInput
        let _ = writeln!(
            out,
            "func (*{ref_name}[Ref, In, Snap]) baml{input_name}() {{}}\n\n\
             func (r *{ref_name}[Ref, In, Snap]) BAMLEncode{go_name}Arg(w *{LIB}.Writer, _ int, _ {LIB}.ElemOps[Ref, In, Snap]) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.ArgMode({LIB}.ArgHandle)\n\
             \tw.Handle(r.Handle())\n\
             }}\n\n\
             func (r *{ref_name}[Ref, In, Snap]) BAMLEncode{go_name}Mixed(w *{LIB}.Writer, _ int, _ {LIB}.ElemOps[Ref, In, Snap]) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.MixedHandle(r.Handle())\n\
             }}\n\n\
             func (r *{ref_name}[Ref, In, Snap]) BAMLEncode{go_name}Any(w *{LIB}.Writer, _ int, _ {LIB}.ElemOps[Ref, In, Snap]) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.RefHandle(r.Handle(), {LIB}.HandleKindInstance, {NATIVE}.Program.TypeID({slot}))\n\
             }}\n"
        );

        // Constructor NewBoxRef + BoxRefFromValue
        let mut ctor_params = vec![
            "ctx context.Context".to_string(),
            format!("ops {LIB}.ElemOps[Ref, In, Snap]"),
        ];
        let mut ctor_body = String::new();
        let mut from_val_body = String::new();
        let mut snap_fields = String::new();
        let mut getters_setters = String::new();

        for (idx, (baml, go_field, fty, pointer)) in fields.iter().enumerate() {
            let pname = format!("arg{idx}_{}", go_field.to_lowercase());
            let getter = if collides_with_ref_method(go_field) {
                format!("{go_field}Field")
            } else {
                go_field.clone()
            };
            let setter = format!("Set{go_field}");

            if fty == &tv {
                ctor_params.push(format!("{pname} In"));
                let _ = writeln!(ctor_body, "\t\tops.EncodeIn(w, {pname}, 0)");
                let _ = writeln!(from_val_body, "\t\tops.EncodeSnap(w, v.{go_field}, 0)");
                let _ = writeln!(snap_fields, "\tout.{go_field} = r.ops.DecodeSnap(rd, 0)");
                let _ = writeln!(
                    getters_setters,
                    "func (r *{ref_name}[Ref, In, Snap]) {getter}(ctx context.Context) (Ref, error) {{\n\
                     \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, r.ops.DecodeRef)\n\
                     }}\n\n\
                     func (r *{ref_name}[Ref, In, Snap]) {setter}(ctx context.Context, val In) error {{\n\
                     \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                     \t\tr.ops.EncodeIn(w, val, 0)\n\
                     \t}})\n\
                     }}\n"
                );
            } else {
                let pty = self.bridge3_input_go_type(fty, &owner);
                let ref_ty = self.bridge3_ref_go_type(fty, &owner);
                ctor_params.push(format!("{pname} {pty}"));
                ctor_body.push_str(&self.encode_input_as_mixed(fty, &owner, &pname, "w", "0", 2));
                let val_expr = if *pointer {
                    let _ = writeln!(
                        from_val_body,
                        "\t\tif v.{go_field} == nil {{\n\t\t\tw.Failf(\"required field {baml} of {} is nil\")\n\t\t\treturn\n\t\t}}",
                        describe_name(name)
                    );
                    format!("*v.{go_field}")
                } else {
                    format!("v.{go_field}")
                };
                from_val_body
                    .push_str(&self.encode_value_as_mixed(fty, &owner, &val_expr, "w", "0", 2));
                let place = Place {
                    root: SiteRoot::Field(slot, idx),
                    path: Vec::new(),
                };
                let dec_typed = self
                    .decode_expr(fty, &owner, &place, "0")
                    .replace("\u{1}r", "rd");
                if *pointer {
                    let _ = writeln!(
                        snap_fields,
                        "\t{{\n\t\t_v := {dec_typed}\n\t\tout.{go_field} = &_v\n\t}}"
                    );
                } else {
                    let _ = writeln!(snap_fields, "\tout.{go_field} = {dec_typed}");
                }
                let dec_expr = self.decode_ref_any_expr(fty, &owner, "rd", "d");
                let enc_stmt = self.encode_input_as_mixed(fty, &owner, "val", "w", "0", 2);
                let _ = writeln!(
                    getters_setters,
                    "func (r *{ref_name}[Ref, In, Snap]) {getter}(ctx context.Context) ({ref_ty}, error) {{\n\
                     \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(rd *{LIB}.Reader, d int) {ref_ty} {{\n\
                     \t\treturn {dec_expr}\n\
                     \t}})\n\
                     }}\n\n\
                     func (r *{ref_name}[Ref, In, Snap]) {setter}(ctx context.Context, val {in_ty}) error {{\n\
                     \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                     {enc_stmt}\t}})\n\
                     }}\n",
                    in_ty = pty,
                );
            }
        }

        let factory_params = if ctor_params.len() > 2 {
            format!(", {}", ctor_params[2..].join(", "))
        } else {
            String::new()
        };
        let factory_args: String = fields
            .iter()
            .enumerate()
            .map(|(idx, (_, go_field, _, _))| format!(", arg{idx}_{}", go_field.to_lowercase()))
            .collect();

        let _ = writeln!(
            out,
            "// New{ref_name} allocates a live generic {go_name} on the BAML heap via baml_lib_alloc_typed.\n\
             func New{ref_name}[Ref, In, Snap any]({}) (*{ref_name}[Ref, In, Snap], error) {{\n\
             \tif err := {NATIVE}.Program.Ensure(); err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \targDesc, err := ops.TypeDesc({NATIVE}.Program)\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \ttypeJSON, err := {LIB}.GenericClassTypeDesc({NATIVE}.Program, {slot}, []string{{argDesc}})\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \th, err := {LIB}.AllocTypedClass(ctx, {NATIVE}.Program, typeJSON, func(w *{LIB}.Writer) {{\n\
             {ctor_body}\t}})\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h, ops), nil\n\
             }}\n\n\
             // {go_name}Factory binds ElemOps[Ref, In, Snap] once so Go callers can pass\n\
             // any concrete value implementing In (e.g. *TeamRef for TeamInput) without casts.\n\
             type {go_name}Factory[Ref, In, Snap any] struct {{\n\
             \tops {LIB}.ElemOps[Ref, In, Snap]\n\
             }}\n\n\
             // {go_name}Of returns a typed factory for allocating live *{ref_name}[Ref, In, Snap] instances.\n\
             func {go_name}Of[Ref, In, Snap any](ops {LIB}.ElemOps[Ref, In, Snap]) {go_name}Factory[Ref, In, Snap] {{\n\
             \treturn {go_name}Factory[Ref, In, Snap]{{ops: ops}}\n\
             }}\n\n\
             func (f {go_name}Factory[Ref, In, Snap]) New(ctx context.Context{factory_params}) (*{ref_name}[Ref, In, Snap], error) {{\n\
             \treturn New{ref_name}(ctx, f.ops{factory_args})\n\
             }}\n\n\
             func (f {go_name}Factory[Ref, In, Snap]) FromValue(ctx context.Context, v {go_name}[Snap]) (*{ref_name}[Ref, In, Snap], error) {{\n\
             \treturn {ref_name}FromValue(ctx, f.ops, v)\n\
             }}\n\n\
             // {ref_name}FromValue allocates a live generic {go_name} from a plain {go_name}[Snap] struct.\n\
             func {ref_name}FromValue[Ref, In, Snap any](ctx context.Context, ops {LIB}.ElemOps[Ref, In, Snap], v {go_name}[Snap]) (*{ref_name}[Ref, In, Snap], error) {{\n\
             \tif err := {NATIVE}.Program.Ensure(); err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \targDesc, err := ops.TypeDesc({NATIVE}.Program)\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \ttypeJSON, err := {LIB}.GenericClassTypeDesc({NATIVE}.Program, {slot}, []string{{argDesc}})\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \th, err := {LIB}.AllocTypedClass(ctx, {NATIVE}.Program, typeJSON, func(w *{LIB}.Writer) {{\n\
             {from_val_body}\t}})\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h, ops), nil\n\
             }}\n\n\
             // Snapshot eagerly copies this live {go_name} into a plain Go {go_name}[Snap] struct.\n\
             func (r *{ref_name}[Ref, In, Snap]) Snapshot(ctx context.Context) ({go_name}[Snap], error) {{\n\
             \tvar out {go_name}[Snap]\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn out, &baml_go.HandleError{{Op: \"snapshot\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \traw, err := r.Program().Library().Snapshot(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn out, err\n\
             \t}}\n\
             \trd := {LIB}.NewReader(raw, r.Program())\n\
             \tif rd.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !rd.TypeID({slot}) {{\n\
             \t\treturn out, rd.Err()\n\
             \t}}\n\
             {snap_fields}\tif err := rd.Done(); err != nil {{\n\
             \t\treturn out, err\n\
             \t}}\n\
             \treturn out, nil\n\
             }}\n\n\
             func (r *{ref_name}[Ref, In, Snap]) Equal(other *{ref_name}[Ref, In, Snap]) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.ObjectHandle.Equal(&other.ObjectHandle)\n\
             }}\n\n\
             func (r *{ref_name}[Ref, In, Snap]) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{ref_name}[Ref, In, Snap]], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \tops := r.ops\n\
             \treturn {LIB}.NewWeakRef(wh, func(h *{LIB}.Handle) *{ref_name}[Ref, In, Snap] {{ return BAMLWrap{ref_name}(h, ops) }}), nil\n\
             }}\n\n\
             {getters_setters}",
            ctor_params.join(", ")
        );

        self.helpers.push_str(&out);
    }

    fn render_bridge3_interface(&mut self, name: &Name, renderable: &BTreeSet<Name>) {
        let Some(Symbol::Interface(iface)) = self.pool.get(name).cloned() else {
            return;
        };
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let owner = name.package().clone();
        let go_name = self.qual_iface(name);
        let ref_name = format!("{go_name}Ref");
        let input_name = format!("{go_name}Input");
        let iface_qn = describe_name(name);

        let mut used: BTreeSet<String> = [
            "Equal",
            "Downgrade",
            "Repr",
            "Close",
            "Release",
            "Handle",
            "Program",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let mut alloc_unique = |base: String| -> String {
            let mut candidate = base;
            while !used.insert(candidate.clone()) {
                candidate.push_str("Field");
            }
            candidate
        };

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// {ref_name} is a live Bridge3 handle to any BAML instance implementing interface `{iface_qn}`.\n\
             type {ref_name} struct {{\n\
             \t{LIB}.ObjectHandle\n\
             }}\n\n\
             // {input_name} accepts *{ref_name} or any implementing concrete *Ref.\n\
             type {input_name} interface {{\n\
             \tbaml{input_name}()\n\
             \tBAMLEncode{go_name}Arg(w *{LIB}.Writer, d int)\n\
             \tBAMLEncode{go_name}Mixed(w *{LIB}.Writer, d int)\n\
             \tBAMLEncode{go_name}Any(w *{LIB}.Writer, d int)\n\
             }}\n\n\
             func BAMLWrap{ref_name}(h *{LIB}.Handle) *{ref_name} {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{ref_name} {{\n\
             \t\treturn &{ref_name}{{ObjectHandle: {LIB}.NewObjectHandle({NATIVE}.Program, h)}}\n\
             \t}})\n\
             }}\n\n\
             func BAMLDecode{ref_name}(r *{LIB}.Reader, _ int) *{ref_name} {{\n\
             \th := r.ReadRefHandle({LIB}.HandleKindInstance, -1)\n\
             \tif r.Err() != nil || h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn BAMLWrap{ref_name}(h)\n\
             }}\n\n\
             func (*{ref_name}) baml{input_name}() {{}}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Arg(w *{LIB}.Writer, _ int) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.ArgMode({LIB}.ArgHandle)\n\
             \tw.Handle(r.Handle())\n\
             }}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Mixed(w *{LIB}.Writer, _ int) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{ref_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.RefHandle(r.Handle(), {LIB}.HandleKindInstance, ^uint32(0))\n\
             }}\n\n\
             func (r *{ref_name}) BAMLEncode{go_name}Any(w *{LIB}.Writer, d int) {{\n\
             \tr.BAMLEncode{go_name}Mixed(w, d)\n\
             }}\n\n\
             func (r *{ref_name}) Equal(other *{ref_name}) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.ObjectHandle.Equal(&other.ObjectHandle)\n\
             }}\n\n\
             func (r *{ref_name}) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{ref_name}], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn {LIB}.NewWeakRef(wh, BAMLWrap{ref_name}), nil\n\
             }}\n"
        );

        // Dynamic named field getters & setters via baml_lib_field_{get,set}_by_name.
        for prop in &iface.fields {
            let fty = self.projection.project(&prop.ty);
            if !self.bridge3_ty_supported(&fty) {
                continue;
            }
            let wire = prop.name.as_str();
            let camel = upper_camel(wire);
            let getter = alloc_unique(camel.clone());
            let setter = alloc_unique(format!("Set{camel}"));
            let ref_ty = self.bridge3_ref_go_type(&fty, &owner);
            let in_ty = self.bridge3_input_go_type(&fty, &owner);
            let dec_expr = self.decode_ref_any_expr(&fty, &owner, "rd", "d");
            let enc_stmt = self.encode_input_as_mixed(&fty, &owner, "val", "w", "0", 2);
            let _ = writeln!(
                out,
                "func (r *{ref_name}) {getter}(ctx context.Context) ({ref_ty}, error) {{\n\
                 \treturn {LIB}.ReadNamedField(ctx, r.Program(), r.Handle(), {wire:?}, func(rd *{LIB}.Reader, d int) {ref_ty} {{\n\
                 \t\treturn {dec_expr}\n\
                 \t}})\n\
                 }}\n\n\
                 func (r *{ref_name}) {setter}(ctx context.Context, val {in_ty}) error {{\n\
                 \treturn {LIB}.WriteNamedField(ctx, r.Program(), r.Handle(), {wire:?}, func(w *{LIB}.Writer) {{\n\
                 {enc_stmt}\t}})\n\
                 }}\n"
            );
        }

        // Dynamic interface instance methods via BeginIfaceMethodRef.
        for m in &iface.methods {
            if !m.is_instance || !m.function.generic_params.is_empty() {
                continue;
            }
            let arg_tys: Vec<(String, GoTy)> = m
                .function
                .arguments
                .iter()
                .map(|a| (a.name.to_string(), self.projection.project(&a.ty)))
                .collect();
            if !arg_tys.iter().all(|(_, ty)| self.bridge3_ty_supported(ty)) {
                continue;
            }
            let only_err = function_returns_only_error(&m.function.return_type);
            let ret_ty = if only_err {
                None
            } else {
                let rty = self.projection.project(&m.function.return_type);
                if !self.bridge3_ty_supported(&rty) {
                    continue;
                }
                Some(rty)
            };
            let wire_method = m.function.name.as_str();
            let method_go = alloc_unique(upper_camel(wire_method));
            let mut sig = vec!["ctx context.Context".to_string()];
            let mut enc_args = String::new();
            for (idx, (aname, aty)) in arg_tys.iter().enumerate() {
                let pname = format!("arg{idx}");
                let pty = self.bridge3_input_go_type(aty, &owner);
                sig.push(format!("{pname} {pty}"));
                let _ = writeln!(enc_args, "\tw.Arg({aname:?})");
                enc_args.push_str(&self.encode_input_as_arg(aty, &owner, &pname, "w", "0", 1));
            }
            sig.push("options ...baml_go.CallOption".to_string());

            let (ret_sig, zero_decl, fail_ret, ok_tail) = match &ret_ty {
                None => (
                    "error".to_string(),
                    String::new(),
                    "return err".to_string(),
                    "\t_ = rd\n\treturn call.End()\n".to_string(),
                ),
                Some(rty) => {
                    let r_go = self.bridge3_ref_go_type(rty, &owner);
                    let dec = self.decode_ref_typed_expr(
                        rty,
                        &owner,
                        &Place {
                            root: SiteRoot::Func(0),
                            path: Vec::new(),
                        },
                        "rd",
                        "0",
                    );
                    (
                        format!("({r_go}, error)"),
                        format!("\tvar zero {r_go}\n"),
                        "return zero, err".to_string(),
                        format!(
                            "\tres := {dec}\n\tif err := call.End(); err != nil {{\n\t\treturn zero, err\n\t}}\n\treturn res, nil\n"
                        ),
                    )
                }
            };
            let w_decl = if arg_tys.is_empty() {
                String::new()
            } else {
                "\tw := call.Writer()\n".to_string()
            };
            let _ = writeln!(
                out,
                "func (r *{ref_name}) {method_go}({}) {ret_sig} {{\n\
                 {zero_decl}\t_, timeout, cancel, err := baml_go.NativeCallOptions(\"{iface_qn}.{wire_method}\", options)\n\
                 \tif err != nil {{\n\
                 \t\t{fail_ret}\n\
                 \t}}\n\
                 \tcall, err := r.Program().BeginIfaceMethodRef(ctx, r.Handle(), {iface_qn:?}, {wire_method:?}, timeout, cancel...)\n\
                 \tif err != nil {{\n\
                 \t\t{fail_ret}\n\
                 \t}}\n\
                 {w_decl}{enc_args}\trd, err := call.Run()\n\
                 \tif err != nil {{\n\
                 \t\t{fail_ret}\n\
                 \t}}\n\
                 {ok_tail}}}\n",
                sig.join(", ")
            );
        }

        // Same-package implementing concrete *FooRef: implement NamedInput + checked As<Foo>(ctx) downcast.
        let mut seen_impls = BTreeSet::new();
        for implementation in &iface.implementations {
            let Ty::Class(cls, args) = &implementation.for_ty else {
                continue;
            };
            if !args.is_empty()
                || cls.package() != &owner
                || !self.bridge3_class_has_ref(cls, renderable)
                || !seen_impls.insert(cls.clone())
            {
                continue;
            }
            let cls_go = self.qual_class(cls);
            let cls_ref = format!("{cls_go}Ref");
            let slot = self.type_slot(cls);
            let as_method = alloc_unique(format!("As{cls_go}"));
            let _ = writeln!(
                out,
                "func (*{cls_ref}) baml{input_name}() {{}}\n\n\
                 func (r *{cls_ref}) BAMLEncode{go_name}Arg(w *{LIB}.Writer, _ int) {{\n\
                 \tif r == nil {{\n\
                 \t\tw.Failf(\"nil *{cls_ref}\")\n\
                 \t\treturn\n\
                 \t}}\n\
                 \tw.ArgMode({LIB}.ArgHandle)\n\
                 \tw.Handle(r.Handle())\n\
                 }}\n\n\
                 func (r *{cls_ref}) BAMLEncode{go_name}Mixed(w *{LIB}.Writer, _ int) {{\n\
                 \tif r == nil {{\n\
                 \t\tw.Failf(\"nil *{cls_ref}\")\n\
                 \t\treturn\n\
                 \t}}\n\
                 \tw.RefHandle(r.Handle(), {LIB}.HandleKindInstance, {NATIVE}.Program.TypeID({slot}))\n\
                 }}\n\n\
                 func (r *{cls_ref}) BAMLEncode{go_name}Any(w *{LIB}.Writer, d int) {{\n\
                 \tr.BAMLEncode{go_name}Mixed(w, d)\n\
                 }}\n\n\
                 // {as_method} downcasts this {ref_name} to *{cls_ref} if the underlying runtime instance is a {cls_go}.\n\
                 func (r *{ref_name}) {as_method}(ctx context.Context) (*{cls_ref}, bool, error) {{\n\
                 \th, ok, err := {LIB}.DowncastHandle(ctx, r.Program(), r.Handle(), {slot})\n\
                 \tif err != nil || !ok {{\n\
                 \t\treturn nil, false, err\n\
                 \t}}\n\
                 \treturn BAMLWrap{cls_ref}(h), true, nil\n\
                 }}\n"
            );
        }

        self.helpers.push_str(&out);
    }

    fn render_bridge3_union(&mut self, owner: &BaseName, key: &GoUnionKey) {
        let union_go = self.qual_union(owner, key);
        let ref_name = self.qual_union_ref_name(owner, key);
        let input_name = format!("{union_go}Input");
        let seal = format!("baml{ref_name}");

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// {ref_name} is the sealed Bridge3 ref union for {union_go}.\n\
             type {ref_name} interface {{\n\
             \t{seal}()\n\
             \tbamlEncode{union_go}RefAny(w *{LIB}.Writer, d int)\n\
             }}\n\n\
             // {input_name} accepts any arm of {union_go} as a native value or live *Ref.\n\
             type {input_name} struct {{\n\
             \tencodeAny func(w *{LIB}.Writer, d int)\n\
             }}\n\n\
             func (u {input_name}) BAMLEncode{union_go}Mixed(w *{LIB}.Writer, d int) {{\n\
             \tif u.encodeAny == nil {{\n\
             \t\tw.Failf(\"uninitialized {input_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tu.encodeAny(w, d)\n\
             }}\n\n\
             func (u {input_name}) BAMLEncode{union_go}Any(w *{LIB}.Writer, d int) {{\n\
             \tu.BAMLEncode{union_go}Mixed(w, d)\n\
             }}\n"
        );

        let union_names = self.names.union(owner, key);
        let arm_infos: Vec<(GoTy, String, String, String)> = key
            .members()
            .iter()
            .map(|m| {
                let arm = union_names.arm(m);
                let as_m = arm.as_method().identifier(&self.current_go).to_string();
                let arm_name = as_m.strip_prefix("As").unwrap_or(&as_m).to_string();
                let wrapper = arm.wrapper().identifier(&self.current_go).to_string();
                let ctor = arm.constructor().identifier(&self.current_go).to_string();
                (m.clone(), arm_name, wrapper, ctor)
            })
            .collect();

        // Arm implementations, ref wrappers (for non-local arms), and input constructors.
        let mut from_val_cases = String::new();
        let mut dec_ref_arms = String::new();

        for (member, arm_name, val_wrapper, _) in &arm_infos {
            let is_local_class_ref = matches!(
                member,
                GoTy::Class(name, args)
                    if args.is_empty()
                        && name.package() == owner
                        && self.bridge3_class_has_ref_ty(name)
            );
            let in_ty = self.bridge3_input_go_type(member, owner);
            let ref_ty = self.bridge3_ref_go_type(member, owner);
            let enc_in_any = self.encode_input_as_any(member, owner, "v", "w", "d", 2);

            if is_local_class_ref {
                let GoTy::Class(name, _) = member else {
                    unreachable!()
                };
                let cls_go = self.qual_class(name);
                let cls_ref = format!("{cls_go}Ref");
                let slot = self.type_slot(name);
                let _ = writeln!(
                    out,
                    "func (*{cls_ref}) {seal}() {{}}\n\
                     func (r *{cls_ref}) bamlEncode{union_go}RefAny(w *{LIB}.Writer, d int) {{ r.BAMLEncode{cls_go}Any(w, d) }}\n"
                );
                let _ = writeln!(
                    dec_ref_arms,
                    "\tif h, ok := r.TryReadRefInstance({slot}); ok {{\n\t\treturn BAMLWrap{cls_ref}(h)\n\t}}"
                );
            } else {
                let ref_arm_wrap = format!("{ref_name}{arm_name}");
                let enc_ref_any = self.encode_ref_as_any(member, owner, "a.Value", "w", "d", 1);
                let _ = writeln!(
                    out,
                    "type {ref_arm_wrap} struct {{ Value {ref_ty} }}\n\
                     func ({ref_arm_wrap}) {seal}() {{}}\n\
                     func (a {ref_arm_wrap}) bamlEncode{union_go}RefAny(w *{LIB}.Writer, d int) {{\n{enc_ref_any}}}\n"
                );
                let trial = self.try_decode_ref_any_arm(member, owner, &ref_arm_wrap, "r", "d");
                dec_ref_arms.push_str(&trial);
            }

            // Option B constructor: <Union>InputNew<Arm>(v <Input(arm)>)
            let _ = writeln!(
                out,
                "func {input_name}New{arm_name}(v {in_ty}) {input_name} {{\n\
                 \treturn {input_name}{{encodeAny: func(w *{LIB}.Writer, d int) {{\n{enc_in_any}\t}}}}\n\
                 }}\n"
            );

            // FromValue case
            let enc_val_any = self.encode_value_as_any(member, owner, "a.Value", "w", "d", 3);
            let _ = writeln!(from_val_cases, "\t\tcase {val_wrapper}:\n{enc_val_any}");
        }

        // FromValue & FromRef converters
        let _ = writeln!(
            out,
            "func {input_name}FromValue(v {union_go}) {input_name} {{\n\
             \treturn {input_name}{{encodeAny: func(w *{LIB}.Writer, d int) {{\n\
             \t\tswitch a := v.Variant().(type) {{\n\
             {from_val_cases}\t\tdefault:\n\
             \t\t\tw.Failf(\"zero or invalid {union_go} value\")\n\
             \t\t}}\n\
             \t}}}}\n\
             }}\n\n\
             func {input_name}FromRef(v {ref_name}) {input_name} {{\n\
             \treturn {input_name}{{encodeAny: func(w *{LIB}.Writer, d int) {{\n\
             \t\tif v == nil {{\n\
             \t\t\tw.Failf(\"nil {ref_name}\")\n\
             \t\t\treturn\n\
             \t\t}}\n\
             \t\tv.bamlEncode{union_go}RefAny(w, d)\n\
             \t}}}}\n\
             }}\n"
        );

        // Self-describing Ref union decoder (trial-safe, never prematurely drops handles!)
        let _ = writeln!(
            out,
            "func BAMLDecode{ref_name}Any(r *{LIB}.Reader, d int) {ref_name} {{\n\
             \tif !r.Enter(d) {{\n\
             \t\treturn nil\n\
             \t}}\n\
             {dec_ref_arms}\tr.Failf(\"value did not match any arm of {ref_name}\")\n\
             \treturn nil\n\
             }}\n"
        );

        self.helpers.push_str(&out);
    }

    fn render_bridge3_union_aliases(&mut self, pkg: &BaseName, union_keys: &[GoUnionKey]) {
        let union_set: BTreeSet<&GoUnionKey> = union_keys.iter().collect();
        let mut aliases: Vec<(Name, GoUnionKey)> = self
            .pool
            .iter()
            .filter_map(|(name, sym)| {
                if name.package() != pkg {
                    return None;
                }
                let Symbol::TypeAlias(alias) = sym else {
                    return None;
                };
                if alias.recursive {
                    return None;
                }
                let GoTy::TypedUnion(key) = self.projection.project(&alias.resolves_to) else {
                    return None;
                };
                union_set.contains(&key).then(|| (name.clone(), key))
            })
            .collect();
        aliases.sort_by(|a, b| a.0.cmp(&b.0));

        for (alias_name, key) in aliases {
            let alias_go = self
                .names
                .project(
                    &BamlFqn::symbol(&alias_name),
                    GoNameKind::TypeAlias,
                    GoVisibility::Exported,
                )
                .identifier(&self.current_go)
                .to_string();
            let union_go = self.qual_union(pkg, &key);
            let union_ref = self.qual_union_ref_name(pkg, &key);
            if alias_go == union_go {
                continue;
            }
            let mut out = format!(
                "type {alias_go}Ref = {union_ref}\n\
                 type {alias_go}Input = {union_go}Input\n\
                 func {alias_go}InputFromValue(v {union_go}) {alias_go}Input {{ return {union_go}InputFromValue(v) }}\n\
                 func {alias_go}InputFromRef(v {alias_go}Ref) {alias_go}Input {{ return {union_go}InputFromRef(v) }}\n"
            );
            let union_names = self.names.union(pkg, &key);
            let members: Vec<(GoTy, String)> = key
                .members()
                .iter()
                .map(|m| {
                    let as_m = union_names
                        .arm(m)
                        .as_method()
                        .identifier(&self.current_go)
                        .to_string();
                    let arm_name = as_m.strip_prefix("As").unwrap_or(&as_m).to_string();
                    (m.clone(), arm_name)
                })
                .collect();
            for (member, arm_name) in members {
                let in_ty = self.bridge3_input_go_type(&member, pkg);
                let _ = writeln!(
                    out,
                    "func {alias_go}InputNew{arm_name}(v {in_ty}) {alias_go}Input {{ return {union_go}InputNew{arm_name}(v) }}"
                );
            }
            out.push('\n');
            self.helpers.push_str(&out);
        }
    }

    fn render_bridge3_root_exports(&mut self) {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::BigPackage, "math/big");

        // Collect all user-projected exported names in the root package so we
        // never collide with user declarations.
        let mut taken = BTreeSet::new();
        for (name, sym) in self.pool.iter() {
            if name.package() != &self.root_baml {
                continue;
            }
            let kind = match sym {
                Symbol::Class(_) => GoNameKind::Class,
                Symbol::Enum(_) => GoNameKind::Enum,
                Symbol::TypeAlias(_) => GoNameKind::TypeAlias,
                Symbol::Function(_) => GoNameKind::Function,
                Symbol::Interface(_) => {
                    let iface = self.qual_iface(name);
                    taken.insert(format!("{iface}Ref"));
                    taken.insert(format!("{iface}Input"));
                    continue;
                }
            };
            let ident = self
                .names
                .project(&BamlFqn::symbol(name), kind, GoVisibility::Exported)
                .identifier(&self.current_go)
                .to_string();
            taken.insert(ident.clone());
            if matches!(sym, Symbol::Class(_)) {
                taken.insert(format!("{ident}Ref"));
                taken.insert(format!("{ident}Input"));
            }
        }

        let mut out = String::new();
        let mut emit_if_free = |name: &str, decl: &str| {
            if !taken.contains(name) {
                out.push_str(decl);
                out.push('\n');
            }
        };

        emit_if_free(
            "AbiInfo",
            &format!(
                "// AbiInfo returns the loaded native BAML library's format, digest, and capabilities.\n\
                 func AbiInfo() (baml_go.AbiInfo, error) {{ return {NATIVE}.Program.AbiInfo() }}\n"
            ),
        );
        emit_if_free(
            "NativeHandleCount",
            &format!(
                "// NativeHandleCount returns the number of live handles tracked by this SDK.\n\
                 func NativeHandleCount() int64 {{\n\
                 \tif err := {NATIVE}.Program.Ensure(); err != nil {{\n\
                 \t\treturn 0\n\
                 \t}}\n\
                 \treturn {NATIVE}.Program.Library().HandleCount()\n\
                 }}\n"
            ),
        );
        emit_if_free(
            "NativeStatsJSON",
            &format!(
                "// NativeStatsJSON returns the raw baml_lib_stats JSON for this SDK.\n\
                 func NativeStatsJSON() []byte {{\n\
                 \tif err := {NATIVE}.Program.Ensure(); err != nil {{\n\
                 \t\treturn nil\n\
                 \t}}\n\
                 \treturn {NATIVE}.Program.Library().Stats()\n\
                 }}\n"
            ),
        );
        emit_if_free("StringRef", &format!("type StringRef = {LIB}.StringRef"));
        emit_if_free(
            "StringInput",
            &format!("type StringInput = {LIB}.StringInput"),
        );
        emit_if_free("BytesRef", &format!("type BytesRef = {LIB}.BytesRef"));
        emit_if_free("BytesInput", &format!("type BytesInput = {LIB}.BytesInput"));
        emit_if_free("BigIntRef", &format!("type BigIntRef = {LIB}.BigIntRef"));
        emit_if_free(
            "BigIntInput",
            &format!("type BigIntInput = {LIB}.BigIntInput"),
        );
        emit_if_free(
            "ListRef",
            &format!("type ListRef[Ref, In, Snap any] = {LIB}.ListRef[Ref, In, Snap]"),
        );
        emit_if_free(
            "ListInput",
            &format!("type ListInput[In any] = {LIB}.ListInput[In]"),
        );
        emit_if_free(
            "MapRef",
            &format!(
                "type MapRef[K comparable, Ref, In, Snap any] = {LIB}.MapRef[K, Ref, In, Snap]"
            ),
        );
        emit_if_free(
            "MapInput",
            &format!("type MapInput[K comparable, In any] = {LIB}.MapInput[K, In]"),
        );
        emit_if_free(
            "MapEntry",
            &format!("type MapEntry[K comparable, V any] = {LIB}.MapEntry[K, V]"),
        );
        emit_if_free(
            "Tuple2Ref",
            &format!("type Tuple2Ref[R0, R1, S0, S1 any] = {LIB}.Tuple2Ref[R0, R1, S0, S1]"),
        );
        emit_if_free("TupleRef", &format!("type TupleRef = {LIB}.TupleRef"));
        emit_if_free(
            "FutureRef",
            &format!("type FutureRef[Ref any] = {LIB}.FutureRef[Ref]"),
        );
        emit_if_free(
            "WeakRef",
            &format!("type WeakRef[T any] = {LIB}.WeakRef[T]"),
        );
        emit_if_free(
            "ThrownError",
            "type ThrownError[T any] = baml_go.ThrownError[T]",
        );
        emit_if_free("HandleError", "type HandleError = baml_go.HandleError");
        emit_if_free(
            "ErrStaleHandle",
            "var ErrStaleHandle = baml_go.ErrStaleHandle",
        );
        emit_if_free(
            "ErrIndexOutOfBounds",
            "var ErrIndexOutOfBounds = baml_go.ErrIndexOutOfBounds",
        );
        emit_if_free(
            "ErrKeyNotFound",
            "var ErrKeyNotFound = baml_go.ErrKeyNotFound",
        );
        emit_if_free("ErrCycle", "var ErrCycle = baml_go.ErrCycle");
        emit_if_free(
            "ErrTypeMismatch",
            "var ErrTypeMismatch = baml_go.ErrTypeMismatch",
        );
        emit_if_free(
            "ErrFieldNotFound",
            "var ErrFieldNotFound = baml_go.ErrFieldNotFound",
        );
        emit_if_free(
            "ErrInvalidOperation",
            "var ErrInvalidOperation = baml_go.ErrInvalidOperation",
        );
        emit_if_free(
            "ErrRuntimeShutdown",
            "var ErrRuntimeShutdown = baml_go.ErrRuntimeShutdown",
        );
        emit_if_free(
            "Str",
            &format!("func Str(s string) {LIB}.StringInput {{ return {LIB}.Str(s) }}"),
        );
        emit_if_free(
            "Bytes",
            &format!("func Bytes(b []byte) {LIB}.BytesInput {{ return {LIB}.Bytes(b) }}"),
        );
        emit_if_free(
            "BigIntArg",
            &format!(
                "func BigIntArg(n *big.Int) {LIB}.BigIntInput {{ return {LIB}.BigIntArg(n) }}"
            ),
        );
        emit_if_free(
            "Slice",
            &format!(
                "func Slice[In any](elems ...In) {LIB}.ListInput[In] {{ return {LIB}.Slice(elems...) }}"
            ),
        );
        emit_if_free(
            "Strings",
            &format!(
                "func Strings(elems ...string) {LIB}.ListInput[{LIB}.StringInput] {{ return {LIB}.Strings(elems...) }}"
            ),
        );
        emit_if_free(
            "MapVal",
            &format!(
                "func MapVal[K comparable, In any](m map[K]In) {LIB}.MapInput[K, In] {{ return {LIB}.MapVal(m) }}"
            ),
        );
        emit_if_free(
            "IntOps",
            &format!(
                "func IntOps() {LIB}.ElemOps[int64, int64, int64] {{ return {LIB}.IntOps() }}"
            ),
        );
        emit_if_free(
            "FloatOps",
            &format!(
                "func FloatOps() {LIB}.ElemOps[float64, float64, float64] {{ return {LIB}.FloatOps() }}"
            ),
        );
        emit_if_free(
            "BoolOps",
            &format!("func BoolOps() {LIB}.ElemOps[bool, bool, bool] {{ return {LIB}.BoolOps() }}"),
        );
        emit_if_free(
            "StringOps",
            &format!(
                "func StringOps() {LIB}.ElemOps[*{LIB}.StringRef, {LIB}.StringInput, string] {{ return {LIB}.StringOps() }}"
            ),
        );
        emit_if_free(
            "BytesOps",
            &format!(
                "func BytesOps() {LIB}.ElemOps[*{LIB}.BytesRef, {LIB}.BytesInput, []byte] {{ return {LIB}.BytesOps() }}"
            ),
        );
        emit_if_free(
            "BigIntOps",
            &format!(
                "func BigIntOps() {LIB}.ElemOps[*{LIB}.BigIntRef, {LIB}.BigIntInput, *big.Int] {{ return {LIB}.BigIntOps() }}"
            ),
        );

        self.helpers.push_str(&out);
    }

    // ------------------------------------------------------------ Bridge3 functions & methods

    /// Renders a non-generic top-level function or class method using Bridge3
    /// `BeginRef` (`TARGET_RETURN_HANDLE`), `Input(T)` params, and `Ref(T)` return.
    /// For instance methods on a `Fields` class `Foo`, emits BOTH `(Foo).Method`
    /// AND `(*FooRef).Method`!
    pub(crate) fn render_bridge3_function(&mut self, routed: &GeneratedFunction<'_>) {
        let function = routed.function;
        let root = self.current_baml.clone();
        let index = self.funcs.len();
        let wire = routed.go_name.wire().to_string();
        let describe = match routed.owner_name {
            Some(owner) => format!("{}.{}", describe_name(owner), function.name),
            None => wire.strip_prefix("user.").unwrap_or(&wire).to_string(),
        };
        let self_ty = routed
            .receiver
            .as_ref()
            .map(|receiver| self.projection.project(&receiver.ty()));
        for argument in &function.arguments {
            self.record_union_orders(&argument.ty);
        }
        self.record_union_orders(&function.return_type);
        let mut reached = Vec::new();
        let mut visited = BTreeSet::new();
        let mut params = Vec::new();
        if let Some(ty) = &self_ty {
            self.reach(ty, &mut visited, &mut reached);
            params.push(self.described_key(ty));
        }
        for argument in &function.arguments {
            let ty = self.projection.project(&argument.ty);
            self.reach(&ty, &mut visited, &mut reached);
            params.push(self.described_key(&ty));
        }
        let returns_key = if matches!(function.return_type, Ty::Never) {
            "never".to_string()
        } else if function.return_type.is_unit() {
            "null".to_string()
        } else {
            let ty = self.projection.project(&function.return_type);
            self.reach(&ty, &mut visited, &mut reached);
            self.described_key(&ty)
        };
        reached.sort_unstable();

        self.funcs.push(FuncOut {
            interface: None,
            go: routed.go_name.identifier(&self.current_go).to_string(),
            owner: routed.owner_name.map(describe_name),
            name: describe,
            params,
            returns: returns_key,
            types: reached,
            param_names: self_ty
                .iter()
                .map(|_| "self".to_string())
                .chain(function.arguments.iter().map(|a| a.name.to_string()))
                .collect(),
            defaulted: self_ty
                .iter()
                .map(|_| false)
                .chain(function.arguments.iter().map(|a| a.default.is_some()))
                .collect(),
        });

        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");

        let go_name = routed.go_name.identifier(&self.current_go).to_string();

        // Option type & setters (accepting Bridge3 Input(T)).
        let option_type = routed
            .option_type
            .as_ref()
            .map(|name| name.identifier(&self.current_go).to_string());
        if let Some(option_type) = &option_type {
            let _ = writeln!(self.body, "\ntype {option_type} = baml_go.CallOption");
            for argument in routed
                .arguments
                .iter()
                .filter(|a| a.argument.default.is_some())
            {
                let setter = argument
                    .option_setter
                    .as_ref()
                    .expect("defaulted argument must have an option setter");
                let ty = self.projection.project(&argument.argument.ty);
                let surface = self.bridge3_input_go_type(&ty, &root);
                let _ = writeln!(
                    self.body,
                    "\nfunc {}(value_ {surface}) {option_type} {{\n\treturn baml_go.NativeArgument({wire:?}, {:?}, value_)\n}}",
                    setter.identifier(&self.current_go),
                    setter.wire().to_string()
                );
            }
        }

        // Emit plain function (or plain Foo method), and if instance method on a
        // Ref-bearing class, ALSO emit the live `*FooRef` method!
        self.emit_bridge3_fn_body(routed, index, &go_name, option_type.as_deref(), false);
        if routed.method_syntax
            && let Some(owner) = routed.owner_name
            && self.bridge3_class_has_ref_ty(owner)
        {
            self.emit_bridge3_fn_body(routed, index, &go_name, option_type.as_deref(), true);
        }
    }

    fn emit_bridge3_fn_body(
        &mut self,
        routed: &GeneratedFunction<'_>,
        index: usize,
        go_name: &str,
        option_type: Option<&str>,
        ref_receiver: bool,
    ) {
        let function = routed.function;
        let root = self.current_baml.clone();
        let wire = routed.go_name.wire().to_string();
        let self_ty = routed
            .receiver
            .as_ref()
            .map(|receiver| self.projection.project(&receiver.ty()));

        let mut signature = vec!["ctx_ context.Context".to_string()];
        for argument in routed
            .arguments
            .iter()
            .filter(|a| a.argument.default.is_none())
        {
            let ty = self.projection.project(&argument.argument.ty);
            let surface = self.bridge3_input_go_type(&ty, &root);
            signature.push(format!(
                "{} {surface}",
                argument.go_name.identifier(&self.current_go)
            ));
        }
        signature.push(format!(
            "options_ ...{}",
            option_type.unwrap_or("baml_go.CallOption")
        ));

        let only_error = function_returns_only_error(&function.return_type);
        let ret_go_ty = if only_error {
            None
        } else {
            let rty = self.projection.project(&function.return_type);
            Some(self.bridge3_ref_go_type(&rty, &root))
        };
        let returns_sig = match &ret_go_ty {
            None => "error".to_string(),
            Some(ty) => format!("({ty}, error)"),
        };
        let fail = |err: &str| {
            if ret_go_ty.is_some() {
                format!("return _bamlZero0_, {err}")
            } else {
                format!("return {err}")
            }
        };

        let receiver_clause = match (&routed.receiver, &self_ty) {
            (Some(_), Some(ty)) if routed.method_syntax => {
                if ref_receiver {
                    let rty = self.bridge3_ref_go_type(ty, &root);
                    format!("(receiver_ {rty}) ")
                } else {
                    let vty = self.go_type(ty, &root);
                    format!("(receiver_ {vty}) ")
                }
            }
            _ => String::new(),
        };

        let mut out = String::new();
        out.push('\n');
        if !ref_receiver {
            render_go_doc_comment(&mut out, go_name, function.docstring.as_deref());
        }
        let _ = writeln!(
            out,
            "func {receiver_clause}{go_name}({}) {returns_sig} {{",
            signature.join(", ")
        );
        if let Some(ty) = &ret_go_ty {
            let _ = writeln!(out, "\tvar _bamlZero0_ {ty}");
        }

        let mut taken = routed
            .arguments
            .iter()
            .map(|a| a.go_name.identifier(&self.current_go).to_string())
            .collect::<BTreeSet<_>>();
        taken.extend([
            "ctx_".to_string(),
            "options_".to_string(),
            "receiver_".to_string(),
        ]);

        let has_options = routed
            .arguments
            .iter()
            .any(|a| a.argument.default.is_some());
        let opts = if has_options { "_bamlOpts_" } else { "_" };
        let _ = writeln!(
            out,
            "\t{opts}, _bamlTimeout_, _bamlCancel_, err_ := baml_go.NativeCallOptions({wire:?}, options_)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
            fail("err_")
        );
        let _ = writeln!(
            out,
            "\t_bamlCall_, err_ := {NATIVE}.Program.BeginRef(ctx_, {index}, _bamlTimeout_, _bamlCancel_...)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
            fail("err_")
        );

        if !routed.arguments.is_empty() || self_ty.is_some() {
            out.push_str("\t\u{1}w := _bamlCall_.Writer()\n");
        }
        let first_param = usize::from(self_ty.is_some());
        if let Some(ty) = &self_ty {
            out.push_str("\t\u{1}w.Arg(\"self\")\n");
            if ref_receiver {
                out.push_str(&self.encode_input_as_arg(ty, &root, "receiver_", "\u{1}w", "0", 1));
            } else {
                out.push_str("\t\u{1}w.Present(true)\n");
                let place = Place {
                    root: SiteRoot::Param(index, 0),
                    path: Vec::new(),
                };
                out.push_str(&self.encode_stmt(ty, &root, "receiver_", "0", 1, Some(&place)));
            }
        }
        for (position, argument) in routed.arguments.iter().enumerate() {
            let ty = self.projection.project(&argument.argument.ty);
            let _ = writeln!(out, "\t\u{1}w.Arg({:?})", argument.argument.name.as_str());
            if argument.argument.default.is_some() {
                let surface = self.bridge3_input_go_type(&ty, &root);
                let param = argument
                    .option_setter
                    .as_ref()
                    .expect("setter")
                    .wire()
                    .to_string();
                let enc = self.encode_input_as_arg(&ty, &root, "_bamlV_", "\u{1}w", "0", 2);
                let _ = writeln!(
                    out,
                    "\tif _bamlAny_, _bamlOk_ := _bamlOpts_[{param:?}]; _bamlOk_ {{\n\
                     \t\t_bamlV_, _bamlTyped_ := _bamlAny_.({surface})\n\
                     \t\tif !_bamlTyped_ {{\n\
                     \t\t\t_bamlCall_.Abort()\n\
                     \t\t\t{}\n\
                     \t\t}}\n\
                     {enc}\t}} else {{\n\
                     \t\t\u{1}w.ArgMode({LIB}.ArgOmitted)\n\
                     \t}}",
                    fail(&format!(
                        "baml_go.NativeArgumentTypeError({wire:?}, {param:?}, _bamlAny_)"
                    ))
                );
            } else {
                let value = argument.go_name.identifier(&self.current_go).to_string();
                let _ = first_param + position;
                out.push_str(&self.encode_input_as_arg(&ty, &root, &value, "\u{1}w", "0", 1));
            }
        }

        let place = Place {
            root: SiteRoot::Func(index),
            path: Vec::new(),
        };
        let mut tail = String::new();
        if function.return_type.is_unit() {
            tail.push_str("\treturn _bamlCall_.End()\n}\n");
        } else if matches!(function.return_type, Ty::Never) {
            let _ = writeln!(
                tail,
                "\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\treturn err_\n\t}}\n\treturn baml_go.UnexpectedNeverReturn({wire:?})\n}}"
            );
        } else {
            let ty = self.projection.project(&function.return_type);
            let expr = self.decode_ref_typed_expr(&ty, &root, &place, "\u{1}r", "0");
            let _ = writeln!(
                tail,
                "\tresult_ := {expr}\n\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\t{}\n\t}}\n\treturn result_, nil\n}}",
                fail("err_")
            );
        }
        let run = if tail.contains("\u{1}r") {
            "\u{1}r, err_ := _bamlCall_.Run()"
        } else {
            "_, err_ = _bamlCall_.Run()"
        };
        let _ = writeln!(
            out,
            "\t{run}\n\tif err_ != nil {{\n\t\t{}\n\t}}",
            fail("err_")
        );
        out.push_str(&tail);

        let zero_count = usize::from(ret_go_ty.is_some());
        self.body
            .push_str(&readable_locals(&out, zero_count, &taken));
    }

    // ------------------------------------------------------------ encoding helpers

    /// Encodes a top-level Bridge3 function argument (`Input(T)`) with its
    /// `ArgPresent` / `ArgHandle` / `ArgMixed` framing byte.
    fn encode_input_as_arg(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::String => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil StringInput\") }} else {{ {val}.EncodeStringArg({w}) }}\n"
            ),
            GoTy::Uint8Array => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BytesInput\") }} else {{ {val}.EncodeBytesArg({w}) }}\n"
            ),
            GoTy::Bigint => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BigIntInput\") }} else {{ {val}.EncodeBigIntArg({w}) }}\n"
            ),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Arg({w}, {depth}) }}\n"
                )
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                let ops = self.build_elem_ops_expr(&args[0], owner);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Arg({w}, {depth}, {ops}) }}\n"
                )
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                let iface_go = self.qual_iface(name);
                let unq = iface_go.rsplit('.').next().unwrap_or(&iface_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {iface_go}Input\") }} else {{ {val}.BAMLEncode{unq}Arg({w}, {depth}) }}\n"
                )
            }
            GoTy::List(inner) => {
                let in_ty = self.bridge3_input_go_type(inner, owner);
                let enc_elem =
                    self.encode_input_as_mixed(inner, owner, "el", "ew", "ed", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil ListInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeListArg({w}, func(ew *{LIB}.Writer, el {in_ty}, ed int) {{\n\
                     {enc_elem}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Map { key, value } => {
                let k_ty = self.go_type(key, owner);
                let v_ty = self.bridge3_input_go_type(value, owner);
                let enc_k = self.encode_map_key_mixed(key, "mk", "kw");
                let enc_v = self.encode_input_as_mixed(value, owner, "mv", "vw", "vd", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil MapInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeMapArg({w}, func(kw *{LIB}.Writer, mk {k_ty}, _ int) {{ {enc_k} }}, func(vw *{LIB}.Writer, mv {v_ty}, vd int) {{\n\
                     {enc_v}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let u_go = self.qual_union(owner, key);
                let unq = u_go.rsplit('.').next().unwrap_or(&u_go);
                format!(
                    "{tabs}{w}.ArgMode({LIB}.ArgMixed)\n{tabs}{val}.BAMLEncode{unq}Mixed({w}, {depth})\n"
                )
            }
            GoTy::Optional(_) => {
                let mixed = self.encode_input_as_mixed(ty, owner, val, w, depth, indent);
                format!("{tabs}{w}.ArgMode({LIB}.ArgMixed)\n{mixed}")
            }
            GoTy::Function(key) => {
                let factory = self.bridge3_host_fn_factory(key, owner);
                format!(
                    "{tabs}{w}.ArgMode({LIB}.ArgPresent)\n{tabs}{w}.HostFn({NATIVE}.Program, {factory}({val}))\n"
                )
            }
            GoTy::Future { .. } => {
                format!(
                    "{tabs}{w}.ArgMode({LIB}.ArgPresent)\n{tabs}if {val} == nil {{ {w}.Failf(\"nil FutureRef\") }} else {{ {w}.Handle({val}.Handle()) }}\n"
                )
            }
            _ => {
                let body = self.encode_input_as_mixed(ty, owner, val, w, depth, indent);
                format!("{tabs}{w}.ArgMode({LIB}.ArgPresent)\n{body}")
            }
        }
    }

    /// Encodes `Input(T)` in Bridge3 mixed typed form (`read_typed_dyn(..., mixed=true)`).
    fn encode_input_as_mixed(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::Int => format!("{tabs}{w}.I64({val})\n"),
            GoTy::Float => format!("{tabs}{w}.F64({val})\n"),
            GoTy::Bool => format!("{tabs}{w}.Bool({val})\n"),
            GoTy::Null => String::new(),
            GoTy::String => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil StringInput\") }} else {{ {val}.EncodeStringMixed({w}) }}\n"
            ),
            GoTy::Uint8Array => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BytesInput\") }} else {{ {val}.EncodeBytesMixed({w}) }}\n"
            ),
            GoTy::Bigint => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BigIntInput\") }} else {{ {val}.EncodeBigIntMixed({w}) }}\n"
            ),
            GoTy::Literal(lit) => self.encode_literal_stmt(lit, val, w, indent),
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!("{tabs}{w}.U32({idx_fn}({w}, {val}))\n")
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Mixed({w}, {depth}) }}\n"
                )
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                let ops = self.build_elem_ops_expr(&args[0], owner);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Mixed({w}, {depth}, {ops}) }}\n"
                )
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                let iface_go = self.qual_iface(name);
                let unq = iface_go.rsplit('.').next().unwrap_or(&iface_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {iface_go}Input\") }} else {{ {val}.BAMLEncode{unq}Mixed({w}, {depth}) }}\n"
                )
            }
            GoTy::Opaque(..) => {
                let owner_fn = self.opaque_owner_fn();
                format!("{tabs}{w}.Handle({owner_fn}({val}.BAMLInput()))\n")
            }
            GoTy::List(inner) => {
                let in_ty = self.bridge3_input_go_type(inner, owner);
                let enc_elem =
                    self.encode_input_as_mixed(inner, owner, "el", "ew", "ed", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil ListInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeListMixed({w}, func(ew *{LIB}.Writer, el {in_ty}, ed int) {{\n\
                     {enc_elem}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Map { key, value } => {
                let k_ty = self.go_type(key, owner);
                let v_ty = self.bridge3_input_go_type(value, owner);
                let enc_k = self.encode_map_key_mixed(key, "mk", "kw");
                let enc_v = self.encode_input_as_mixed(value, owner, "mv", "vw", "vd", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil MapInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeMapMixed({w}, func(kw *{LIB}.Writer, mk {k_ty}, _ int) {{ {enc_k} }}, func(vw *{LIB}.Writer, mv {v_ty}, vd int) {{\n\
                     {enc_v}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Optional(inner) => {
                let deref = if self.input_is_nillable(inner) {
                    val.to_string()
                } else {
                    format!("(*{val})")
                };
                let body = self.encode_input_as_mixed(inner, owner, &deref, w, depth, indent + 1);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Present(false)\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{w}.Present(true)\n\
                     {body}{tabs}}}\n"
                )
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let u_go = self.qual_union(owner, key);
                let unq = u_go.rsplit('.').next().unwrap_or(&u_go);
                format!("{tabs}{val}.BAMLEncode{unq}Mixed({w}, {depth})\n")
            }
            GoTy::Future { .. } => {
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil FutureRef\") }} else {{ {w}.Handle({val}.Handle()) }}\n"
                )
            }
            GoTy::Function(key) => {
                let factory = self.bridge3_host_fn_factory(key, owner);
                format!("{tabs}{w}.HostFn({NATIVE}.Program, {factory}({val}))\n")
            }
            GoTy::Tuple(key) => {
                let mut out = format!("{tabs}{w}.MixedInline()\n");
                for (i, slot) in key.slots().iter().enumerate() {
                    let field = format!("{val}.Item{i}");
                    out.push_str(
                        &self.encode_value_as_mixed(slot, owner, &field, w, depth, indent),
                    );
                }
                out
            }
            _ => {
                let stmt = self.encode_stmt(ty, owner, val, depth, indent, None);
                stmt.replace("\u{1}w", w)
            }
        }
    }

    /// Encodes a plain Go value `T` in Bridge3 mixed typed form (`ValueInline` + fields).
    fn encode_value_as_mixed(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::Int => format!("{tabs}{w}.I64({val})\n"),
            GoTy::Float => format!("{tabs}{w}.F64({val})\n"),
            GoTy::Bool => format!("{tabs}{w}.Bool({val})\n"),
            GoTy::Null => String::new(),
            GoTy::String => format!("{tabs}{w}.MixedInline()\n{tabs}{w}.String({val})\n"),
            GoTy::Uint8Array => format!("{tabs}{w}.MixedInline()\n{tabs}{w}.Bytes({val})\n"),
            GoTy::Bigint => format!("{tabs}{w}.MixedInline()\n{tabs}{w}.Bigint({val})\n"),
            GoTy::Literal(lit) => self.encode_literal_stmt(lit, val, w, indent),
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!("{tabs}{w}.U32({idx_fn}({w}, {val}))\n")
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!("{tabs}{val}.BAMLEncode{unq}Mixed({w}, {depth})\n")
            }
            GoTy::List(inner) => {
                let elem = self.encode_value_as_mixed(inner, owner, "el_", w, depth, indent + 1);
                format!(
                    "{tabs}{w}.MixedInline()\n\
                     {tabs}{w}.Len(len({val}))\n\
                     {tabs}for _, el_ := range {val} {{\n\
                     {tabs}\t_ = el_\n\
                     {elem}{tabs}}}\n"
                )
            }
            GoTy::Map { key, value } => {
                let enc_k = self.encode_map_key_mixed(key, "mk_", w);
                let enc_v = self.encode_value_as_mixed(value, owner, "mv_", w, depth, indent + 1);
                format!(
                    "{tabs}{w}.MixedInline()\n\
                     {tabs}{w}.Len(len({val}))\n\
                     {tabs}for mk_, mv_ := range {val} {{\n\
                     {tabs}\t{enc_k}\n\
                     {enc_v}{tabs}}}\n"
                )
            }
            GoTy::Optional(inner) => {
                let deref = if matches!(inner.as_ref(), GoTy::Bigint) {
                    val.to_string()
                } else {
                    format!("(*{val})")
                };
                let body = self.encode_value_as_mixed(inner, owner, &deref, w, depth, indent + 1);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Present(false)\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{w}.Present(true)\n\
                     {body}{tabs}}}\n"
                )
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let u_go = self.qual_union(owner, key);
                format!(
                    "{tabs}{u_go}InputFromValue({val}).BAMLEncode{}Mixed({w}, {depth})\n",
                    u_go.rsplit('.').next().unwrap_or(&u_go)
                )
            }
            GoTy::Tuple(key) => {
                let mut out = format!("{tabs}{w}.MixedInline()\n");
                for (i, slot) in key.slots().iter().enumerate() {
                    let field = format!("{val}.Item{i}");
                    out.push_str(
                        &self.encode_value_as_mixed(slot, owner, &field, w, depth, indent),
                    );
                }
                out
            }
            _ => {
                let stmt = self.encode_stmt(ty, owner, val, depth, indent, None);
                stmt.replace("\u{1}w", w)
            }
        }
    }

    /// Encodes `Input(T)` in self-describing form (with `TagRefHandle` for handles).
    fn encode_input_as_any(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::Int => format!("{tabs}{w}.U8({LIB}.TagInt)\n{tabs}{w}.I64({val})\n"),
            GoTy::Float => format!("{tabs}{w}.U8({LIB}.TagFloat)\n{tabs}{w}.F64({val})\n"),
            GoTy::Bool => format!("{tabs}{w}.U8({LIB}.TagBool)\n{tabs}{w}.Bool({val})\n"),
            GoTy::Null => format!("{tabs}{w}.U8({LIB}.TagNull)\n"),
            GoTy::String => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil StringInput\") }} else {{ {val}.EncodeStringAny({w}) }}\n"
            ),
            GoTy::Uint8Array => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BytesInput\") }} else {{ {val}.EncodeBytesAny({w}) }}\n"
            ),
            GoTy::Bigint => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil BigIntInput\") }} else {{ {val}.EncodeBigIntAny({w}) }}\n"
            ),
            GoTy::Literal(lit) => {
                self.encode_value_as_any(&literal_surface(lit), owner, val, w, depth, indent)
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!(
                    "{tabs}{w}.U8({LIB}.TagEnum)\n{tabs}{w}.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}{w}.U32({idx_fn}({w}, {val}))\n"
                )
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Any({w}, {depth}) }}\n"
                )
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                let ops = self.build_elem_ops_expr(&args[0], owner);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {cls_go}Input\") }} else {{ {val}.BAMLEncode{unq}Any({w}, {depth}, {ops}) }}\n"
                )
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                let iface_go = self.qual_iface(name);
                let unq = iface_go.rsplit('.').next().unwrap_or(&iface_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil {iface_go}Input\") }} else {{ {val}.BAMLEncode{unq}Any({w}, {depth}) }}\n"
                )
            }
            GoTy::List(inner) => {
                let in_ty = self.bridge3_input_go_type(inner, owner);
                let enc_elem = self.encode_input_as_any(inner, owner, "el", "ew", "ed", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil ListInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeListAny({w}, func(ew *{LIB}.Writer, el {in_ty}, ed int) {{\n\
                     {enc_elem}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Map { key, value } => {
                let k_ty = self.go_type(key, owner);
                let v_ty = self.bridge3_input_go_type(value, owner);
                let enc_k = self.encode_map_key_any(key, "mk", "kw");
                let enc_v = self.encode_input_as_any(value, owner, "mv", "vw", "vd", indent + 2);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.Failf(\"nil MapInput\")\n\
                     {tabs}}} else {{\n\
                     {tabs}\t{val}.EncodeMapAny({w}, func(kw *{LIB}.Writer, mk {k_ty}, _ int) {{ {enc_k} }}, func(vw *{LIB}.Writer, mv {v_ty}, vd int) {{\n\
                     {enc_v}{tabs}\t}}, {depth})\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Optional(inner) => {
                let deref = if self.input_is_nillable(inner) {
                    val.to_string()
                } else {
                    format!("(*{val})")
                };
                let body = self.encode_input_as_any(inner, owner, &deref, w, depth, indent + 1);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.U8({LIB}.TagNull)\n\
                     {tabs}}} else {{\n\
                     {body}{tabs}}}\n"
                )
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let u_go = self.qual_union(owner, key);
                let unq = u_go.rsplit('.').next().unwrap_or(&u_go);
                format!("{tabs}{val}.BAMLEncode{unq}Any({w}, {depth})\n")
            }
            GoTy::Future { .. } => {
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil FutureRef\") }} else {{ {w}.RefHandle({val}.Handle(), {LIB}.HandleKindFuture, ^uint32(0)) }}\n"
                )
            }
            _ => {
                let stmt = self.encode_value_as_any(ty, owner, val, w, depth, indent);
                stmt
            }
        }
    }

    /// Encodes a plain Go value `T` in self-describing form.
    fn encode_value_as_any(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::Int => format!("{tabs}{w}.U8({LIB}.TagInt)\n{tabs}{w}.I64({val})\n"),
            GoTy::Float => format!("{tabs}{w}.U8({LIB}.TagFloat)\n{tabs}{w}.F64({val})\n"),
            GoTy::Bool => format!("{tabs}{w}.U8({LIB}.TagBool)\n{tabs}{w}.Bool({val})\n"),
            GoTy::Null => format!("{tabs}{w}.U8({LIB}.TagNull)\n"),
            GoTy::String => format!("{tabs}{w}.U8({LIB}.TagString)\n{tabs}{w}.String({val})\n"),
            GoTy::Uint8Array => format!("{tabs}{w}.U8({LIB}.TagBytes)\n{tabs}{w}.Bytes({val})\n"),
            GoTy::Bigint => format!("{tabs}{w}.U8({LIB}.TagBigint)\n{tabs}{w}.Bigint({val})\n"),
            GoTy::Literal(lit) => {
                self.encode_value_as_any(&literal_surface(lit), owner, val, w, depth, indent)
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!(
                    "{tabs}{w}.U8({LIB}.TagEnum)\n{tabs}{w}.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}{w}.U32({idx_fn}({w}, {val}))\n"
                )
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!("{tabs}{val}.BAMLEncode{unq}Any({w}, {depth})\n")
            }
            GoTy::List(inner) => {
                let elem = self.encode_value_as_any(inner, owner, "el_", w, depth, indent + 1);
                format!(
                    "{tabs}{w}.U8({LIB}.TagList)\n\
                     {tabs}{w}.Len(len({val}))\n\
                     {tabs}for _, el_ := range {val} {{\n\
                     {elem}{tabs}}}\n"
                )
            }
            GoTy::Map { key, value } => {
                let enc_k = self.encode_map_key_any(key, "mk_", w);
                let enc_v = self.encode_value_as_any(value, owner, "mv_", w, depth, indent + 1);
                format!(
                    "{tabs}{w}.U8({LIB}.TagMap)\n\
                     {tabs}{w}.Len(len({val}))\n\
                     {tabs}for mk_, mv_ := range {val} {{\n\
                     {tabs}\t{enc_k}\n\
                     {enc_v}{tabs}}}\n"
                )
            }
            GoTy::Optional(inner) => {
                let deref = if matches!(inner.as_ref(), GoTy::Bigint) {
                    val.to_string()
                } else {
                    format!("(*{val})")
                };
                let body = self.encode_value_as_any(inner, owner, &deref, w, depth, indent + 1);
                format!(
                    "{tabs}if {val} == nil {{\n\
                     {tabs}\t{w}.U8({LIB}.TagNull)\n\
                     {tabs}}} else {{\n\
                     {body}{tabs}}}\n"
                )
            }
            _ => {
                let enc = self.dyn_encoder(ty, owner);
                format!("{tabs}{enc}({w}, {val}, {depth})\n")
            }
        }
    }

    /// Encodes a `Ref(T)` value in self-describing form (used by `<Union>Ref` arms).
    fn encode_ref_as_any(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::String => format!("{tabs}{val}.EncodeStringAny({w})\n"),
            GoTy::Uint8Array => format!("{tabs}{val}.EncodeBytesAny({w})\n"),
            GoTy::Bigint => format!("{tabs}{val}.EncodeBigIntAny({w})\n"),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!("{tabs}{val}.BAMLEncode{unq}Any({w}, {depth})\n")
            }
            GoTy::List(_) => {
                format!("{tabs}{w}.RefHandle({val}.Handle(), {LIB}.HandleKindList, ^uint32(0))\n")
            }
            GoTy::Map { .. } => {
                format!("{tabs}{w}.RefHandle({val}.Handle(), {LIB}.HandleKindMap, ^uint32(0))\n")
            }
            GoTy::Tuple(_) => {
                format!("{tabs}{w}.RefHandle({val}.Handle(), {LIB}.HandleKindTuple, ^uint32(0))\n")
            }
            GoTy::Future { .. } => {
                format!("{tabs}{w}.RefHandle({val}.Handle(), {LIB}.HandleKindFuture, ^uint32(0))\n")
            }
            _ => self.encode_value_as_any(ty, owner, val, w, depth, indent),
        }
    }

    fn encode_literal_stmt(
        &mut self,
        lit: &GoLiteral,
        val: &str,
        w: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match lit {
            GoLiteral::String(s) => format!(
                "{tabs}if {val} != {s:?} {{ {w}.FailMismatch(\"expected literal %q, got %q\", {s:?}, {val}) }}\n"
            ),
            GoLiteral::Int(i) => format!(
                "{tabs}if {val} != {i} {{ {w}.FailMismatch(\"expected literal %d, got %d\", int64({i}), {val}) }}\n"
            ),
            GoLiteral::Bool(b) => format!(
                "{tabs}if {val} != {b} {{ {w}.FailMismatch(\"expected literal %t, got %t\", {b}, {val}) }}\n"
            ),
            GoLiteral::Float(f) => format!(
                "{tabs}if {val} != baml_go.MustFloatLiteral({f:?}) {{ {w}.FailMismatch(\"expected float literal {f}\") }}\n"
            ),
            GoLiteral::Bigint(n) => format!(
                "{tabs}if {val} == nil || {val}.Cmp(baml_go.MustBigIntLiteral({n:?})) != 0 {{ {w}.FailMismatch(\"expected bigint literal {n}\") }} else {{ {w}.Bigint({val}) }}\n"
            ),
        }
    }

    fn encode_map_key_mixed(&mut self, key: &GoTy, val: &str, w: &str) -> String {
        match key {
            GoTy::String => format!("{LIB}.EncodeMapStringKey({w}, {val}, 0)"),
            GoTy::Enum(name) => {
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!("{w}.U32({idx_fn}({w}, {val}))")
            }
            _ => format!("{w}.String({val})"),
        }
    }

    fn encode_map_key_any(&mut self, key: &GoTy, val: &str, w: &str) -> String {
        match key {
            GoTy::String => format!("{w}.U8({LIB}.TagString); {w}.String({val})"),
            GoTy::Enum(name) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!(
                    "{w}.U8({LIB}.TagEnum); {w}.U32({NATIVE}.Program.TypeID({slot})); {w}.U32({idx_fn}({w}, {val}))"
                )
            }
            _ => format!("{w}.U8({LIB}.TagString); {w}.String({val})"),
        }
    }

    fn decode_map_key_any(&mut self, key: &GoTy, r: &str) -> String {
        match key {
            GoTy::String => format!("{LIB}.DecodeMapStringKey({r}, 0)"),
            GoTy::Enum(name) => {
                let slot = self.type_slot(name);
                let (_, dec_fn) = self.enum_codec(name);
                let dec_fn = dec_fn.replace('\u{1}', "");
                let ty = self.go_type(key, name.package());
                format!(
                    "func() {ty} {{ if {r}.Tag({LIB}.TagEnum) != {LIB}.TagEnum || !{r}.TypeID({slot}) {{ return \"\" }}; return {dec_fn}({r}) }}()"
                )
            }
            _ => format!("{r}.SDString()"),
        }
    }

    // ------------------------------------------------------------ decoding helpers

    /// Decodes a Bridge3 typed-ref result (`result_ref_held` -> `ref_typed`),
    /// where handle-bearing types cross as raw `u64` handle IDs.
    fn decode_ref_typed_expr(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        place: &Place,
        r: &str,
        depth: &str,
    ) -> String {
        match ty {
            GoTy::Int => format!("{r}.I64()"),
            GoTy::Float => format!("{r}.F64()"),
            GoTy::Bool => format!("{r}.Bool()"),
            GoTy::Null => "baml_go.Null{}".to_string(),
            GoTy::Literal(lit) => match lit {
                GoLiteral::String(s) => format!("{s:?}"),
                GoLiteral::Int(i) => format!("int64({i})"),
                GoLiteral::Bool(b) => b.to_string(),
                GoLiteral::Float(f) => format!("baml_go.MustFloatLiteral({f:?})"),
                GoLiteral::Bigint(n) => {
                    format!("{r}.BigintLiteral(baml_go.MustBigIntLiteral({n:?}))")
                }
            },
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let (_, dec) = self.enum_codec(name);
                let dec = dec.replace('\u{1}', "");
                format!("{dec}({r})")
            }
            GoTy::String => format!("{LIB}.WrapStringRef({NATIVE}.Program, {r}.Handle())"),
            GoTy::Uint8Array => format!("{LIB}.WrapBytesRef({NATIVE}.Program, {r}.Handle())"),
            GoTy::Bigint => format!("{LIB}.WrapBigIntRef({NATIVE}.Program, {r}.Handle())"),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLWrap{cls_unq}Ref({r}.Handle())")
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let ops = self.build_elem_ops_expr(&args[0], owner);
                format!("{pkg_prefix}BAMLWrap{cls_unq}Ref({r}.Handle(), {ops})")
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let iface_unq = self
                    .qual_iface(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLDecode{iface_unq}Ref({r}, {depth})")
            }
            GoTy::Opaque(..) => {
                let dec = self.opaque_decoder(ty, owner);
                format!("{dec}({r})")
            }
            GoTy::List(inner) => {
                let ops = self.build_list_ops_expr(inner, owner);
                format!("{LIB}.WrapListRef({NATIVE}.Program, {r}.Handle(), {ops})")
            }
            GoTy::Map { key, value } => {
                let ops = self.build_map_ops_expr(key, value, owner);
                format!("{LIB}.WrapMapRef({NATIVE}.Program, {r}.Handle(), {ops})")
            }
            GoTy::Tuple(key) => self.build_tuple_wrap_expr(key, owner, &format!("{r}.Handle()")),
            GoTy::Future { value } => {
                let r_ty = self.bridge3_ref_go_type(value, owner);
                let dec = self.decode_ref_any_expr(value, owner, "fr", "fd");
                format!(
                    "{LIB}.WrapFutureRef({NATIVE}.Program, {r}.Handle(), func(fr *{LIB}.Reader, fd int) {r_ty} {{ return {dec} }})"
                )
            }
            GoTy::Optional(inner) => {
                let ret_ty = self.bridge3_ref_go_type(ty, owner);
                let inner_expr =
                    self.decode_ref_typed_expr(inner, owner, &place.step("o"), r, depth);
                if self.ref_is_nillable(inner) {
                    format!(
                        "func() {ret_ty} {{ if !{r}.Present() {{ return nil }}; return {inner_expr} }}()"
                    )
                } else {
                    format!(
                        "func() {ret_ty} {{ if !{r}.Present() {{ return nil }}; x := {inner_expr}; return &x }}()"
                    )
                }
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let ref_name = self.qual_union_ref_name(owner, key);
                let member_keys: Vec<String> = key
                    .members()
                    .iter()
                    .map(|m| self.described_key(m))
                    .collect();
                let site = self.new_site(place, Some(member_keys));
                let union_names = self.names.union(owner, key);
                let arms: Vec<(GoTy, String)> = key
                    .members()
                    .iter()
                    .map(|m| {
                        let as_m = union_names
                            .arm(m)
                            .as_method()
                            .identifier(&self.current_go)
                            .to_string();
                        let arm_name = as_m.strip_prefix("As").unwrap_or(&as_m).to_string();
                        (m.clone(), arm_name)
                    })
                    .collect();
                let mut cases = String::new();
                for (i, (member, arm_name)) in arms.iter().enumerate() {
                    let arm_place = Place {
                        root: SiteRoot::Site(site),
                        path: vec![format!("m{i}")],
                    };
                    let inner_expr =
                        self.decode_ref_typed_expr(member, owner, &arm_place, r, depth);
                    let is_local_class = matches!(
                        member,
                        GoTy::Class(name, args)
                            if args.is_empty()
                                && name.package() == owner
                                && self.bridge3_class_has_ref_ty(name)
                    );
                    if is_local_class {
                        let _ = writeln!(cases, "\t\tcase {i}: return {inner_expr}");
                    } else {
                        let _ = writeln!(
                            cases,
                            "\t\tcase {i}: return {ref_name}{arm_name}{{Value: {inner_expr}}}"
                        );
                    }
                }
                format!(
                    "func() {ref_name} {{\n\t\tswitch {r}.Arm({site}) {{\n{cases}\t\t}}\n\t\treturn nil\n\t}}()"
                )
            }
            GoTy::Function(key) => {
                let helper = self.bridge3_returned_fn_helper(key, owner);
                format!("{helper}({r}.Handle())")
            }
            _ => {
                let expr = self.decode_expr(ty, owner, place, depth);
                expr.replace("\u{1}r", r)
            }
        }
    }

    /// Decodes a self-describing Bridge3 ref value (`ref_value_held` / `ref_dynamic`,
    /// used by `field_get`, `list_get`, `map_get`, `tuple_get`, `future_await`, S7 callback args, S8 closure returns).
    fn decode_ref_any_expr(&mut self, ty: &GoTy, owner: &BaseName, r: &str, depth: &str) -> String {
        match ty {
            GoTy::Int => format!("{r}.SDInt()"),
            GoTy::Float => format!("{r}.SDFloat()"),
            GoTy::Bool => format!("{r}.SDBool()"),
            GoTy::Null => format!(
                "func() baml_go.Null {{ {r}.Tag({LIB}.TagNull); return baml_go.Null{{}} }}()"
            ),
            GoTy::Literal(GoLiteral::String(_)) => {
                self.imports
                    .add_generator(GeneratorIdent::ContextPackage, "context");
                format!(
                    "func() string {{ if {r}.PeekTag() == {LIB}.TagString {{ return {r}.SDString() }}; if sr := {r}.ReadRefString(); sr != nil {{ s, _ := sr.Snapshot(context.Background()); return s }}; return \"\" }}()"
                )
            }
            GoTy::Literal(GoLiteral::Bigint(_)) => {
                self.imports
                    .add_generator(GeneratorIdent::ContextPackage, "context");
                self.imports
                    .add_generator(GeneratorIdent::BigPackage, "math/big");
                format!(
                    "func() *big.Int {{ if {r}.PeekTag() == {LIB}.TagBigint {{ return {r}.SDBigint() }}; if br := {r}.ReadRefBigInt(); br != nil {{ n, _ := br.Snapshot(context.Background()); return n }}; return nil }}()"
                )
            }
            GoTy::Literal(lit) => self.decode_ref_any_expr(&literal_surface(lit), owner, r, depth),
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let slot = self.type_slot(name);
                let (_, dec) = self.enum_codec(name);
                let dec = dec.replace('\u{1}', "");
                let go = self.go_type(ty, owner);
                format!(
                    "func() {go} {{ if {r}.Tag({LIB}.TagEnum) != {LIB}.TagEnum || !{r}.TypeID({slot}) {{ return \"\" }}; return {dec}({r}) }}()"
                )
            }
            GoTy::String => format!("{r}.ReadRefString()"),
            GoTy::Uint8Array => format!("{r}.ReadRefBytes()"),
            GoTy::Bigint => format!("{r}.ReadRefBigInt()"),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLDecode{cls_unq}Ref({r}, {depth})")
            }
            GoTy::Class(name, args)
                if args.len() == 1 && self.bridge3_class_has_generic_ref_ty(name) =>
            {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let ops = self.build_elem_ops_expr(&args[0], owner);
                format!("{pkg_prefix}BAMLDecode{cls_unq}Ref({r}, {ops})")
            }
            GoTy::Interface(name) if self.bridge3_iface_has_ref(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let iface_unq = self
                    .qual_iface(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLDecode{iface_unq}Ref({r}, {depth})")
            }
            GoTy::List(inner) => {
                let ops = self.build_list_ops_expr(inner, owner);
                format!(
                    "{LIB}.WrapListRef({NATIVE}.Program, {r}.ReadRefHandle({LIB}.HandleKindList, -1), {ops})"
                )
            }
            GoTy::Map { key, value } => {
                let ops = self.build_map_ops_expr(key, value, owner);
                format!(
                    "{LIB}.WrapMapRef({NATIVE}.Program, {r}.ReadRefHandle({LIB}.HandleKindMap, -1), {ops})"
                )
            }
            GoTy::Tuple(key) => {
                let h = format!("{r}.ReadRefHandle({LIB}.HandleKindTuple, -1)");
                self.build_tuple_wrap_expr(key, owner, &h)
            }
            GoTy::Future { value } => {
                let r_ty = self.bridge3_ref_go_type(value, owner);
                let dec = self.decode_ref_any_expr(value, owner, "fr", "fd");
                format!(
                    "{LIB}.WrapFutureRef({NATIVE}.Program, {r}.ReadRefHandle({LIB}.HandleKindFuture, -1), func(fr *{LIB}.Reader, fd int) {r_ty} {{ return {dec} }})"
                )
            }
            GoTy::Optional(inner) => {
                let ret_ty = self.bridge3_ref_go_type(ty, owner);
                let inner_expr = self.decode_ref_any_expr(inner, owner, r, depth);
                if self.ref_is_nillable(inner) {
                    format!(
                        "func() {ret_ty} {{ if {r}.PeekTag() == {LIB}.TagNull {{ {r}.U8(); return nil }}; return {inner_expr} }}()"
                    )
                } else {
                    format!(
                        "func() {ret_ty} {{ if {r}.PeekTag() == {LIB}.TagNull {{ {r}.U8(); return nil }}; x := {inner_expr}; return &x }}()"
                    )
                }
            }
            GoTy::TypedUnion(key) if self.bridge3_union_has_ref(key) => {
                let pkg_prefix = self.qual_pkg_prefix(owner);
                let u_ref_unq = self.unq_union_ref_name(owner, key);
                format!("{pkg_prefix}BAMLDecode{u_ref_unq}Any({r}, {depth})")
            }
            GoTy::Function(key) => {
                let helper = self.bridge3_returned_fn_helper(key, owner);
                format!("{helper}({r}.ReadRefHandle({LIB}.HandleKindFunction, -1))")
            }
            _ => {
                let expr = self.dyn_decode_expr(ty, owner, depth, None);
                expr.replace("\u{1}r", r)
            }
        }
    }

    /// Generates one trial arm inside `BAMLDecode<Union>RefAny` without ever
    /// adopting/dropping a handle on a non-matching arm.
    fn try_decode_ref_any_arm(
        &mut self,
        member: &GoTy,
        owner: &BaseName,
        wrapper: &str,
        r: &str,
        depth: &str,
    ) -> String {
        match member {
            GoTy::Int => format!(
                "\tif {r}.PeekTag() == {LIB}.TagInt {{\n\t\treturn {wrapper}{{Value: {r}.SDInt()}}\n\t}}\n"
            ),
            GoTy::Float => format!(
                "\tif {r}.PeekTag() == {LIB}.TagFloat {{\n\t\treturn {wrapper}{{Value: {r}.SDFloat()}}\n\t}}\n"
            ),
            GoTy::Bool => format!(
                "\tif {r}.PeekTag() == {LIB}.TagBool {{\n\t\treturn {wrapper}{{Value: {r}.SDBool()}}\n\t}}\n"
            ),
            GoTy::String => format!(
                "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindString {{\n\t\treturn {wrapper}{{Value: {r}.ReadRefString()}}\n\t}}\n"
            ),
            GoTy::Uint8Array => format!(
                "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindBytes {{\n\t\treturn {wrapper}{{Value: {r}.ReadRefBytes()}}\n\t}}\n"
            ),
            GoTy::Bigint => format!(
                "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindBigInt {{\n\t\treturn {wrapper}{{Value: {r}.ReadRefBigInt()}}\n\t}}\n"
            ),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let slot = self.type_slot(name);
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!(
                    "\tif h, ok := {r}.TryReadRefInstance({slot}); ok {{\n\t\treturn {wrapper}{{Value: {pkg_prefix}BAMLWrap{cls_unq}Ref(h)}}\n\t}}\n"
                )
            }
            GoTy::List(_) => {
                let dec = self.decode_ref_any_expr(member, owner, r, depth);
                format!(
                    "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindList {{\n\t\treturn {wrapper}{{Value: {dec}}}\n\t}}\n"
                )
            }
            GoTy::Map { .. } => {
                let dec = self.decode_ref_any_expr(member, owner, r, depth);
                format!(
                    "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindMap {{\n\t\treturn {wrapper}{{Value: {dec}}}\n\t}}\n"
                )
            }
            GoTy::Tuple(_) => {
                let dec = self.decode_ref_any_expr(member, owner, r, depth);
                format!(
                    "\tif _, hk, _, ok := {r}.PeekRefHandle(); ok && hk == {LIB}.HandleKindTuple {{\n\t\treturn {wrapper}{{Value: {dec}}}\n\t}}\n"
                )
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let dec = self.decode_ref_any_expr(member, owner, r, depth);
                let _ = name;
                format!(
                    "\tif {r}.PeekTag() == {LIB}.TagEnum {{\n\t\treturn {wrapper}{{Value: {dec}}}\n\t}}\n"
                )
            }
            _ => {
                let dec = self.decode_ref_any_expr(member, owner, r, depth);
                format!(
                    "\t{{\n\t\tmark := {r}.Mark()\n\t\tv := {dec}\n\t\tif {r}.Err() == nil {{\n\t\t\treturn {wrapper}{{Value: v}}\n\t\t}}\n\t\t{r}.Reset(mark)\n\t}}\n"
                )
            }
        }
    }

    /// Decodes a self-describing snapshot element (`baml_lib_snapshot` -> `e.dynamic`).
    fn decode_snap_any_expr(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        r: &str,
        depth: &str,
    ) -> String {
        match ty {
            GoTy::Int => format!("{r}.SDInt()"),
            GoTy::Float => format!("{r}.SDFloat()"),
            GoTy::Bool => format!("{r}.SDBool()"),
            GoTy::String => format!("{r}.SDString()"),
            GoTy::Uint8Array => format!("{r}.SDBytes()"),
            GoTy::Bigint => format!("{r}.SDBigint()"),
            GoTy::Null => format!(
                "func() baml_go.Null {{ {r}.Tag({LIB}.TagNull); return baml_go.Null{{}} }}()"
            ),
            GoTy::Literal(lit) => self.decode_snap_any_expr(&literal_surface(lit), owner, r, depth),
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let slot = self.type_slot(name);
                let (_, dec) = self.enum_codec(name);
                let dec = dec.replace('\u{1}', "");
                let go = self.go_type(ty, owner);
                format!(
                    "func() {go} {{ if {r}.Tag({LIB}.TagEnum) != {LIB}.TagEnum || !{r}.TypeID({slot}) {{ return \"\" }}; return {dec}({r}) }}()"
                )
            }
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLDecode{cls_unq}SnapshotAny({r}, {depth})")
            }
            GoTy::Optional(inner) => {
                let snap_ty = self.go_type(ty, owner);
                let inner_expr = self.decode_snap_any_expr(inner, owner, r, depth);
                if matches!(inner.as_ref(), GoTy::Bigint) {
                    format!(
                        "func() {snap_ty} {{ if {r}.PeekTag() == {LIB}.TagNull {{ {r}.U8(); return nil }}; return {inner_expr} }}()"
                    )
                } else {
                    format!(
                        "func() {snap_ty} {{ if {r}.PeekTag() == {LIB}.TagNull {{ {r}.U8(); return nil }}; x := {inner_expr}; return &x }}()"
                    )
                }
            }
            GoTy::List(inner) => {
                let elem_ty = self.go_type(inner, owner);
                let elem_expr = self.decode_snap_any_expr(inner, owner, r, depth);
                format!(
                    "func() []{elem_ty} {{ if {r}.Tag({LIB}.TagList) != {LIB}.TagList {{ return nil }}; n := {r}.Len(); out := make([]{elem_ty}, n); for i := range out {{ out[i] = {elem_expr} }}; return out }}()"
                )
            }
            GoTy::Map { key, value } => {
                let k_ty = self.go_type(key, owner);
                let v_ty = self.go_type(value, owner);
                let dec_k = self.decode_map_key_any(key, r);
                let dec_v = self.decode_snap_any_expr(value, owner, r, depth);
                format!(
                    "func() map[{k_ty}]{v_ty} {{ if {r}.Tag({LIB}.TagMap) != {LIB}.TagMap {{ return nil }}; n := {r}.Len(); out := make(map[{k_ty}]{v_ty}, n); for i := 0; i < n && {r}.Err() == nil; i++ {{ k := {dec_k}; out[k] = {dec_v} }}; return out }}()"
                )
            }
            _ => {
                let expr = self.dyn_decode_expr(ty, owner, depth, None);
                expr.replace("\u{1}r", r)
            }
        }
    }

    fn build_elem_ops_expr(&mut self, inner: &GoTy, owner: &BaseName) -> String {
        match inner {
            GoTy::Int => format!("{LIB}.IntOps()"),
            GoTy::Float => format!("{LIB}.FloatOps()"),
            GoTy::Bool => format!("{LIB}.BoolOps()"),
            GoTy::String => format!("{LIB}.StringOps()"),
            GoTy::Uint8Array => format!("{LIB}.BytesOps()"),
            GoTy::Bigint => format!("{LIB}.BigIntOps()"),
            GoTy::Class(name, args) if args.is_empty() && self.bridge3_class_has_ref_ty(name) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}{cls_unq}RefOps()")
            }
            _ => {
                let r_ty = self.bridge3_ref_go_type(inner, owner);
                let i_ty = self.bridge3_input_go_type(inner, owner);
                let s_ty = self.go_type(inner, owner);
                let dec_ref = self.decode_ref_any_expr(inner, owner, "er", "ed");
                let enc_in = self.encode_input_as_mixed(inner, owner, "ev", "ew", "ed", 2);
                let enc_snap = self.encode_value_as_mixed(inner, owner, "sv", "sw", "sd", 2);
                let dec_snap = self.decode_snap_any_expr(inner, owner, "sr", "sd");
                format!(
                    "{LIB}.ElemOps[{r_ty}, {i_ty}, {s_ty}]{{\n\
                     \tDecodeRef: func(er *{LIB}.Reader, ed int) {r_ty} {{ return {dec_ref} }},\n\
                     \tEncodeIn: func(ew *{LIB}.Writer, ev {i_ty}, ed int) {{\n{enc_in}\t}},\n\
                     \tEncodeSnap: func(sw *{LIB}.Writer, sv {s_ty}, sd int) {{\n{enc_snap}\t}},\n\
                     \tDecodeSnap: func(sr *{LIB}.Reader, sd int) {s_ty} {{ return {dec_snap} }},\n\
                     \tTypeDesc: func(_ *{LIB}.Program) (string, error) {{ return `{{\"kind\":\"unknown\"}}`, nil }},\n\
                     }}"
                )
            }
        }
    }

    fn build_list_ops_expr(&mut self, inner: &GoTy, owner: &BaseName) -> String {
        let r_ty = self.bridge3_ref_go_type(inner, owner);
        let i_ty = self.bridge3_input_go_type(inner, owner);
        let s_ty = self.go_type(inner, owner);
        let dec_ref = self.decode_ref_any_expr(inner, owner, "lr", "ld");
        let enc_in = self.encode_input_as_mixed(inner, owner, "lv", "lw", "ld", 2);
        let dec_snap = self.decode_snap_any_expr(inner, owner, "sr", "sd");
        format!(
            "{LIB}.ListOps[{r_ty}, {i_ty}, {s_ty}]{{\n\
             \tDecodeRef: func(lr *{LIB}.Reader, ld int) {r_ty} {{ return {dec_ref} }},\n\
             \tEncodeIn: func(lw *{LIB}.Writer, lv {i_ty}, ld int) {{\n{enc_in}\t}},\n\
             \tDecodeSnap: func(sr *{LIB}.Reader, sd int) {s_ty} {{ return {dec_snap} }},\n\
             }}"
        )
    }

    fn build_map_ops_expr(&mut self, key: &GoTy, value: &GoTy, owner: &BaseName) -> String {
        let k_ty = self.go_type(key, owner);
        let r_ty = self.bridge3_ref_go_type(value, owner);
        let i_ty = self.bridge3_input_go_type(value, owner);
        let s_ty = self.go_type(value, owner);
        let enc_k = self.encode_map_key_mixed(key, "mk", "kw");
        let dec_k = self.decode_map_key_any(key, "kr");
        let dec_ref = self.decode_ref_any_expr(value, owner, "mr", "md");
        let enc_in = self.encode_input_as_mixed(value, owner, "mv", "mw", "md", 2);
        let dec_snap = self.decode_snap_any_expr(value, owner, "sr", "sd");
        format!(
            "{LIB}.MapOps[{k_ty}, {r_ty}, {i_ty}, {s_ty}]{{\n\
             \tEncodeKey: func(kw *{LIB}.Writer, mk {k_ty}, _ int) {{ {enc_k} }},\n\
             \tDecodeKey: func(kr *{LIB}.Reader, _ int) {k_ty} {{ return {dec_k} }},\n\
             \tDecodeRef: func(mr *{LIB}.Reader, md int) {r_ty} {{ return {dec_ref} }},\n\
             \tEncodeIn: func(mw *{LIB}.Writer, mv {i_ty}, md int) {{\n{enc_in}\t}},\n\
             \tDecodeSnap: func(sr *{LIB}.Reader, sd int) {s_ty} {{ return {dec_snap} }},\n\
             }}"
        )
    }

    fn build_tuple_wrap_expr(
        &mut self,
        key: &crate::types::GoTupleKey,
        owner: &BaseName,
        handle_expr: &str,
    ) -> String {
        let slots = key.slots();
        if slots.len() == 2 {
            let r0 = self.bridge3_ref_go_type(&slots[0], owner);
            let r1 = self.bridge3_ref_go_type(&slots[1], owner);
            let s0 = self.go_type(&slots[0], owner);
            let s1 = self.go_type(&slots[1], owner);
            let d0 = self.decode_ref_any_expr(&slots[0], owner, "tr", "td");
            let d1 = self.decode_ref_any_expr(&slots[1], owner, "tr", "td");
            let sn0 = self.decode_snap_any_expr(&slots[0], owner, "sr", "sd");
            let sn1 = self.decode_snap_any_expr(&slots[1], owner, "sr", "sd");
            format!(
                "{LIB}.WrapTuple2Ref({NATIVE}.Program, {handle_expr}, \
                 func(tr *{LIB}.Reader, td int) {r0} {{ return {d0} }}, \
                 func(tr *{LIB}.Reader, td int) {r1} {{ return {d1} }}, \
                 func(sr *{LIB}.Reader, sd int) {s0} {{ return {sn0} }}, \
                 func(sr *{LIB}.Reader, sd int) {s1} {{ return {sn1} }})"
            )
        } else {
            let mut decs = Vec::new();
            let mut snaps = Vec::new();
            for s in slots {
                let d = self.decode_ref_any_expr(s, owner, "tr", "td");
                let sn = self.decode_snap_any_expr(s, owner, "sr", "sd");
                decs.push(format!(
                    "func(tr *{LIB}.Reader, td int) any {{ return {d} }}"
                ));
                snaps.push(format!(
                    "func(sr *{LIB}.Reader, sd int) any {{ return {sn} }}"
                ));
            }
            format!(
                "{LIB}.WrapTupleRef({NATIVE}.Program, {handle_expr}, []func(*{LIB}.Reader, int) any{{{}}}, []func(*{LIB}.Reader, int) any{{{}}})",
                decs.join(", "),
                snaps.join(", ")
            )
        }
    }

    // ------------------------------------------------------------ S7 callbacks & S8 closures

    /// Emits a Bridge3 S7 host-callback adapter factory: reads `*Ref` args from
    /// BAML, invokes the plain Go callback, and encodes mixed return values.
    fn bridge3_host_fn_factory(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        let name = self.helper_name("bridge3HostFn");
        let cb_ty = self.bridge3_callback_go_type(key, owner);
        let n_params = key.required_params().count();

        let mut read_args = String::new();
        let mut call_args = vec!["ctx".to_string()];
        for (i, p) in key.required_params().enumerate() {
            let pty = p.ty().clone();
            let dec = self.decode_ref_any_expr(&pty, owner, "args", "0");
            let _ = writeln!(read_args, "\t\ta{i} := {dec}");
            call_args.push(format!("a{i}"));
        }

        let mut body = format!(
            "func {name}(fn {cb_ty}) {LIB}.HostFn {{\n\
             \treturn func(ctx context.Context, args *{LIB}.Reader, w *{LIB}.Writer) uint32 {{\n\
             \t\tif !args.Count({n_params}) {{\n\
             \t\t\treturn w.ArgumentError({NATIVE}.Program, args.Err())\n\
             \t\t}}\n\
             {read_args}\t\tif err := args.Done(); err != nil {{\n\
             \t\t\treturn w.ArgumentError({NATIVE}.Program, err)\n\
             \t\t}}\n"
        );

        let returns_err = key.throws().returns_error();
        match (key.returns(), returns_err) {
            (GoCallbackReturn::Null, false) => {
                let _ = writeln!(
                    body,
                    "\t\tfn({})\n\t\tw.U8({LIB}.TagNull)\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Null, true) => {
                let _ = writeln!(
                    body,
                    "\t\tif err := fn({}); err != nil {{\n\t\t\treturn w.Failure({NATIVE}.Program, err)\n\t\t}}\n\t\tw.U8({LIB}.TagNull)\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Never, false) => {
                let _ = writeln!(
                    body,
                    "\t\tfn({})\n\t\treturn w.ContractViolation({NATIVE}.Program, \"callback declared to return never returned\")",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Never, true) => {
                let _ = writeln!(
                    body,
                    "\t\tif err := fn({}); err != nil {{\n\t\t\treturn w.Failure({NATIVE}.Program, err)\n\t\t}}\n\t\treturn w.ContractViolation({NATIVE}.Program, \"callback declared to return never returned\")",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Value(ret), false) => {
                let ret = ret.as_ref().clone();
                let enc = self.encode_input_as_any(&ret, owner, "res", "w", "0", 2);
                let _ = writeln!(
                    body,
                    "\t\tres := fn({})\n{enc}\t\tif w.Err() != nil {{\n\t\t\treturn w.ContractViolation({NATIVE}.Program, w.Err().Error())\n\t\t}}\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Value(ret), true) => {
                let ret = ret.as_ref().clone();
                let enc = self.encode_input_as_any(&ret, owner, "res", "w", "0", 2);
                let _ = writeln!(
                    body,
                    "\t\tres, err := fn({})\n\t\tif err != nil {{\n\t\t\treturn w.Failure({NATIVE}.Program, err)\n\t\t}}\n{enc}\t\tif w.Err() != nil {{\n\t\t\treturn w.ContractViolation({NATIVE}.Program, w.Err().Error())\n\t\t}}\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
        }
        body.push_str("\t}\n}\n\n");
        self.helpers.push_str(&body);
        name
    }

    /// Emits a Bridge3 S8 returned-closure wrapper calling `BeginValueRef`.
    fn bridge3_returned_fn_helper(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        let name = self.helper_name("bridge3Closure");
        let fn_ty = self.bridge3_returned_fn_go_type(key, owner);
        let n_params = key.required_params().count();

        let mut sig_params = vec!["ctx context.Context".to_string()];
        let mut enc_args = String::new();
        for (i, p) in key.required_params().enumerate() {
            let pty = p.ty().clone();
            let in_ty = self.bridge3_input_go_type(&pty, owner);
            sig_params.push(format!("a{i} {in_ty}"));
            enc_args.push_str(&self.encode_input_as_any(
                &pty,
                owner,
                &format!("a{i}"),
                "w",
                "0",
                2,
            ));
        }
        sig_params.push("options ...baml_go.CallOption".to_string());

        let ret_ty = key.ret().map(|r| self.bridge3_ref_go_type(r, owner));
        let (ret_sig, zero_decl, fail_ret, ok_tail) = match (key.ret(), &ret_ty) {
            (Some(ret), Some(rty)) => {
                let dec = self.decode_ref_any_expr(ret, owner, "rd", "0");
                (
                    format!("({rty}, error)"),
                    format!("\t\tvar zero {rty}\n"),
                    "return zero, err".to_string(),
                    format!(
                        "\t\tres := {dec}\n\t\tif err := call.End(); err != nil {{\n\t\t\treturn zero, err\n\t\t}}\n\t\treturn res, nil"
                    ),
                )
            }
            _ => (
                "error".to_string(),
                String::new(),
                "return err".to_string(),
                "\t\t_ = rd.Any(0)\n\t\treturn call.End()".to_string(),
            ),
        };

        let body = format!(
            "func {name}(h *{LIB}.Handle) {fn_ty} {{\n\
             \treturn func({}) {ret_sig} {{\n\
             {zero_decl}\t\t_, timeout, cancel, err := baml_go.NativeCallOptions(\"closure\", options)\n\
             \t\tif err != nil {{\n\
             \t\t\t{fail_ret}\n\
             \t\t}}\n\
             \t\tcall, err := {NATIVE}.Program.BeginValueRef(ctx, h, timeout, cancel...)\n\
             \t\tif err != nil {{\n\
             \t\t\t{fail_ret}\n\
             \t\t}}\n\
             \t\tw := call.Writer()\n\
             \t\tw.U32({n_params})\n\
             {enc_args}\t\trd, err := call.Run()\n\
             \t\tif err != nil {{\n\
             \t\t\t{fail_ret}\n\
             \t\t}}\n\
             {ok_tail}\n\
             \t}}\n\
             }}\n\n",
            sig_params.join(", ")
        );
        self.helpers.push_str(&body);
        name
    }
}
