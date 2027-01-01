//! Bridge3 Format v7 single-type handle-only codegen for Go.
//!
//! Every BAML `class` emits ONE Go handle type (`*Person` embedding
//! `bamllib.ObjectHandle`), every BAML union emits ONE sealed Go interface
//! (`Billing`), scalars and leaves (`string`, `[]byte`, `*big.Int`, `int64`,
//! `float64`, `bool`, enums) cross inline in both directions, and containers
//! (`*ListRef[T]`, `*MapRef[K, V]`, `*Tuple2Ref[T0, T1]`, `*TupleRef`,
//! `*FutureRef[T]`) cross strictly as live handles with explicit constructors
//! (`NewListRef`, `NewMapRef`, `NewTuple2Ref`).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use baml_base::Name as BaseName;
use baml_sdkgen_types::{ClassCrossing, Name, Symbol, Ty, describe_name};

use crate::{
    GeneratedFunction, function_returns_only_error,
    names::{BamlFqn, GoNameKind, GoVisibility},
    native::{
        FuncOut, LIB, NATIVE, NativeRenderer, collides_with_ref_method, readable_locals, supported,
    },
    render_go_doc_comment,
    rendering::GeneratorIdent,
    types::{GoCallbackReturn, GoFunctionKey, GoLiteral, GoTy, GoUnionKey},
};

impl NativeRenderer<'_> {
    /// Whether `name` gets a generated non-generic handle class (`*Foo`) surface.
    pub(crate) fn bridge3_class_has_handle(
        &self,
        name: &Name,
        renderable: &BTreeSet<Name>,
    ) -> bool {
        renderable.contains(name) && self.bridge3_class_has_handle_ty(name)
    }

    pub(crate) fn bridge3_class_has_handle_ty(&self, name: &Name) -> bool {
        matches!(
            self.pool.get(name),
            Some(Symbol::Class(class))
                if class.crossing == ClassCrossing::Fields && class.generic_params.is_empty()
        )
    }

    /// Whether `name` is a generic `ClassCrossing::Fields` class (`*Box[T]`).
    pub(crate) fn bridge3_generic_class_has_handle(
        &self,
        name: &Name,
        renderable: &BTreeSet<Name>,
    ) -> bool {
        renderable.contains(name) && self.bridge3_generic_class_has_handle_ty(name)
    }

    pub(crate) fn bridge3_generic_class_has_handle_ty(&self, name: &Name) -> bool {
        matches!(
            self.pool.get(name),
            Some(Symbol::Class(class))
                if class.crossing == ClassCrossing::Fields && !class.generic_params.is_empty()
        )
    }

    /// Whether `name` is a Bridge3 interface handle (`*Named` or `*Container[T]`).
    pub(crate) fn bridge3_interface_has_handle_ty(&self, name: &Name) -> bool {
        self.bridge3_interfaces.contains(name)
            && matches!(self.pool.get(name), Some(Symbol::Interface(_)))
    }

    /// Whether `ty` is supported on the Bridge3 direct single-type handle surface.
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
            | GoTy::EnumVariant(..)
            | GoTy::Media(_)
            | GoTy::Json
            | GoTy::ReflectedType
            | GoTy::RecursiveAlias(_) => true,
            GoTy::Class(name, args) => {
                (args.is_empty() && self.bridge3_class_has_handle_ty(name))
                    || (!args.is_empty()
                        && self.bridge3_generic_class_has_handle_ty(name)
                        && args.iter().all(|a| self.bridge3_ty_supported(a)))
            }
            GoTy::Interface(name, args) => {
                self.bridge3_interface_has_handle_ty(name)
                    && args.iter().all(|a| self.bridge3_ty_supported(a))
            }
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
            GoTy::TypedUnion(key) => key.members().iter().all(|m| self.bridge3_ty_supported(m)),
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

    /// Whether `routed` should be rendered directly via `render_bridge3_function`.
    pub(crate) fn can_use_bridge3_function(&self, routed: &GeneratedFunction<'_>) -> bool {
        let function = routed.function;
        if routed.implements.is_some() || !function.generic_params.is_empty() {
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

    // ------------------------------------------------------------ unified surface types

    #[allow(clippy::unused_self)]
    pub(crate) fn bridge3_is_nillable(&self, ty: &GoTy) -> bool {
        matches!(
            ty,
            GoTy::Bigint
                | GoTy::List(_)
                | GoTy::Map { .. }
                | GoTy::Tuple(_)
                | GoTy::Future { .. }
                | GoTy::Function(_)
                | GoTy::Class(..)
                | GoTy::Interface(..)
                | GoTy::TypedUnion(_)
                | GoTy::DynamicUnion { .. }
                | GoTy::Json
                | GoTy::Optional(_)
        )
    }

    pub(crate) fn bridge3_optional_nillable<'a>(&self, ty: &'a GoTy) -> Option<&'a GoTy> {
        match ty {
            GoTy::Optional(inner) if self.bridge3_is_nillable(inner) => Some(inner),
            _ => None,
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

    fn qual_interface(&mut self, name: &Name) -> String {
        let target = self.packages.get(name.package());
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
        self.names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::InterfaceToken,
                GoVisibility::Exported,
            )
            .identifier(&self.current_go)
            .to_string()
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

    fn unq_union_name(&self, owner: &BaseName, key: &GoUnionKey) -> String {
        let u = self
            .names
            .union(owner, key)
            .type_name()
            .identifier(&self.current_go)
            .to_string();
        u.rsplit('.').next().unwrap_or(&u).to_string()
    }

    /// Single Go type for `ty` in value/param/return positions (except callbacks:
    /// pass `returned_fn = true` for returned BAML closures).
    pub(crate) fn bridge3_go_type(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        returned_fn: bool,
    ) -> String {
        match ty {
            GoTy::String => "string".to_string(),
            GoTy::Uint8Array => "[]byte".to_string(),
            GoTy::Bigint => {
                self.imports
                    .add_generator(GeneratorIdent::BigPackage, "math/big");
                "*big.Int".to_string()
            }
            GoTy::Class(name, args) => {
                let base = self.qual_class(name);
                if args.is_empty() {
                    format!("*{base}")
                } else {
                    let arg_tys: Vec<String> = args
                        .iter()
                        .map(|a| self.bridge3_go_type(a, owner, true))
                        .collect();
                    format!("*{base}[{}]", arg_tys.join(", "))
                }
            }
            GoTy::Interface(name, args) => {
                let base = self.qual_interface(name);
                if args.is_empty() {
                    format!("*{base}")
                } else {
                    let arg_tys: Vec<String> = args
                        .iter()
                        .map(|a| self.bridge3_go_type(a, owner, true))
                        .collect();
                    format!("*{base}[{}]", arg_tys.join(", "))
                }
            }
            GoTy::List(inner) => {
                self.lib_import();
                if let Some(opt_inner) = self.bridge3_optional_nillable(inner) {
                    let elem = self.bridge3_go_type(opt_inner, owner, true);
                    format!("*{LIB}.OptionalListRef[{elem}]")
                } else {
                    let elem = self.bridge3_go_type(inner, owner, true);
                    format!("*{LIB}.ListRef[{elem}]")
                }
            }
            GoTy::Map { key, value } => {
                self.lib_import();
                let k = self.bridge3_go_type(key, owner, false);
                if let Some(opt_val) = self.bridge3_optional_nillable(value) {
                    let v = self.bridge3_go_type(opt_val, owner, true);
                    format!("*{LIB}.OptionalMapRef[{k}, {v}]")
                } else {
                    let v = self.bridge3_go_type(value, owner, true);
                    format!("*{LIB}.MapRef[{k}, {v}]")
                }
            }
            GoTy::Tuple(key) => {
                self.lib_import();
                let slots = key.slots();
                if slots.len() == 2 {
                    let t0 = self.bridge3_go_type(&slots[0], owner, true);
                    let t1 = self.bridge3_go_type(&slots[1], owner, true);
                    format!("*{LIB}.Tuple2Ref[{t0}, {t1}]")
                } else {
                    format!("*{LIB}.TupleRef")
                }
            }
            GoTy::Future { value } => {
                self.lib_import();
                let v = self.bridge3_go_type(value, owner, true);
                format!("*{LIB}.FutureRef[{v}]")
            }
            GoTy::Optional(inner) => {
                let inner_go = self.bridge3_go_type(inner, owner, returned_fn);
                if self.bridge3_is_nillable(inner) {
                    inner_go
                } else {
                    format!("*{inner_go}")
                }
            }
            GoTy::TypedUnion(key) => self.qual_union(owner, key),
            GoTy::Function(key) => {
                if returned_fn {
                    self.bridge3_returned_fn_go_type(key, owner)
                } else {
                    self.bridge3_callback_go_type(key, owner)
                }
            }
            _ => self.go_type(ty, owner),
        }
    }

    fn bridge3_callback_go_type(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let mut params = vec!["context.Context".to_string()];
        for p in key.required_params() {
            params.push(self.bridge3_go_type(p.ty(), owner, true));
        }
        let mut returns = Vec::new();
        if let Some(ret) = key.ret() {
            returns.push(self.bridge3_go_type(ret, owner, false));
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

    fn bridge3_returned_fn_go_type(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        self.runtime_import();
        let mut params = vec!["context.Context".to_string()];
        for p in key.required_params() {
            params.push(self.bridge3_go_type(p.ty(), owner, false));
        }
        params.push("...baml_go.CallOption".to_string());
        match key.ret() {
            Some(ret) => {
                let r = self.bridge3_go_type(ret, owner, true);
                format!("func({}) ({r}, error)", params.join(", "))
            }
            None => format!("func({}) error", params.join(", ")),
        }
    }

    // ------------------------------------------------------------ per-package handles & unions

    /// Emits class constructors/getters/setters/lifecycle methods, sealed union
    /// interfaces, union alias constructors, and root Bridge3 exports across all
    /// generated packages.
    pub(crate) fn render_bridge3_handles(&mut self, renderable: &BTreeSet<Name>) {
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
                    name.package() == pkg && self.bridge3_class_has_handle(name, renderable)
                })
                .map(|(name, _)| name.clone())
                .collect();
            class_names.sort();

            let mut generic_class_names: Vec<Name> = self
                .pool
                .iter()
                .filter(|(name, _)| {
                    name.package() == pkg && self.bridge3_generic_class_has_handle(name, renderable)
                })
                .map(|(name, _)| name.clone())
                .collect();
            generic_class_names.sort();

            let mut interface_names: Vec<Name> = self
                .bridge3_interfaces
                .iter()
                .filter(|name| name.package() == pkg && self.bridge3_interface_has_handle_ty(name))
                .cloned()
                .collect();
            interface_names.sort();

            let union_keys: Vec<GoUnionKey> = self
                .projection
                .typed_unions_in(pkg)
                .filter(|key| {
                    crate::supported_go_type(
                        &GoTy::TypedUnion((*key).clone()),
                        renderable,
                        self.bridge3_interfaces,
                    )
                })
                .cloned()
                .collect();

            let mut rec_aliases: Vec<Name> = self
                .pool
                .iter()
                .filter_map(|(name, sym)| {
                    if name.package() != pkg || describe_name(name) == "baml.json.json" {
                        return None;
                    }
                    let Symbol::TypeAlias(alias) = sym else {
                        return None;
                    };
                    if !alias.recursive {
                        return None;
                    }
                    let (body, defined) = self.alias_body(name);
                    if !defined
                        || matches!(&body, GoTy::RecursiveAlias(t) if t == name)
                        || !crate::supported_go_type(&body, renderable, self.bridge3_interfaces)
                    {
                        return None;
                    }
                    Some(name.clone())
                })
                .collect();
            rec_aliases.sort();

            if class_names.is_empty()
                && generic_class_names.is_empty()
                && interface_names.is_empty()
                && union_keys.is_empty()
                && rec_aliases.is_empty()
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
            for name in &interface_names {
                self.render_bridge3_interface(name);
            }
            for key in &union_keys {
                self.render_bridge3_union(pkg, key);
            }
            self.render_bridge3_union_aliases(pkg, &union_keys);
            for name in &rec_aliases {
                let alias_go = self.go_type(&GoTy::RecursiveAlias(name.clone()), pkg);
                let (encoder, decoder) = self.alias_codec(name);
                let qn = describe_name(name);
                let _ = writeln!(
                    self.registrations,
                    "\t{LIB}.RegisterCodec[{alias_go}](&{LIB}.Codec[{alias_go}]{{\n\
                     \t\tType: {LIB}.AliasType({qn:?}),\n\
                     \t\tRealizedTy: func(*{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return {LIB}.RTTypeAliasByName({qn:?}), nil }},\n\
                     \t\tEncode: func(w *{LIB}.Writer, v {alias_go}, d int) {{\n\
                     \t\t\tif {LIB}.IsNilInput(v) {{\n\
                     \t\t\t\tw.WriteSlotNull()\n\
                     \t\t\t\treturn\n\
                     \t\t\t}}\n\
                     \t\t\t{encoder}(w, v, d)\n\
                     \t\t}},\n\
                     \t\tDecode: func(r *{LIB}.Reader, d int) {alias_go} {{\n\
                     \t\t\tvar zero {alias_go}\n\
                     \t\t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
                     \t\t\t\tr.U8()\n\
                     \t\t\t\treturn zero\n\
                     \t\t\t}}\n\
                     \t\t\treturn {decoder}(r, d)\n\
                     \t\t}},\n\
                     \t}})"
                );
            }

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
        let fields = self.class_fields(name);
        let field_count = fields.len();

        // Register *Foo handle decoder & *ThrownError[*Foo] wrapper in init().
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterRefDecoder({slot}, func(h *{LIB}.Handle) any {{ return BAMLWrap{go_name}(h) }}, {LIB}.MakeThrownError[*{go_name}])"
        );

        let mut out = String::new();

        // BAMLWrapFoo / BAMLDecodeFoo / BAMLEncodeFooSlot
        let _ = writeln!(
            out,
            "func BAMLWrap{go_name}(h *{LIB}.Handle) *{go_name} {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{go_name} {{\n\
             \t\treturn &{go_name}{{ObjectHandle: {LIB}.NewObjectHandle({NATIVE}.Program, h)}}\n\
             \t}})\n\
             }}\n\n\
             func BAMLDecode{go_name}(r *{LIB}.Reader) *{go_name} {{\n\
             \th := r.ReadSlotRefHandle({LIB}.HandleKindInstance, {slot})\n\
             \tif r.Err() != nil || h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn BAMLWrap{go_name}(h)\n\
             }}\n\n\
             func (r *{go_name}) BAMLEncode{go_name}Slot(w *{LIB}.Writer) {{\n\
             \tif r == nil {{\n\
             \t\tw.Failf(\"nil *{go_name}\")\n\
             \t\treturn\n\
             \t}}\n\
             \tw.WriteSlotHandle(r.Handle())\n\
             }}\n"
        );

        // Constructor NewFoo(ctx, fields...)
        let constructible =
            matches!(self.pool.get(name), Some(Symbol::Class(c)) if c.constructible);
        let all_fields_b3 = fields
            .iter()
            .all(|(_, _, fty, _)| self.bridge3_ty_supported(fty));
        if constructible && all_fields_b3 {
            let ctor_name = self
                .names
                .project(
                    &BamlFqn::symbol(name),
                    GoNameKind::ClassConstructor,
                    GoVisibility::Exported,
                )
                .identifier(&self.current_go)
                .to_string();
            let mut ctor_params = vec!["ctx context.Context".to_string()];
            let mut ctor_body = String::new();
            for (idx, (_, go_field, fty, _)) in fields.iter().enumerate() {
                let pname = format!("arg{idx}_{}", go_field.to_lowercase());
                let pty = self.bridge3_go_type(fty, &owner, false);
                ctor_params.push(format!("{pname} {pty}"));
                ctor_body.push_str(&self.encode_bridge3_slot(fty, &owner, &pname, "w", 2, false));
            }
            let _ = writeln!(
                out,
                "// {ctor_name} allocates a live {go_name} on the BAML heap.\n\
                 func {ctor_name}({}) (*{go_name}, error) {{\n\
                 \th, err := {LIB}.AllocClass(ctx, {NATIVE}.Program, {slot}, {field_count}, func(w *{LIB}.Writer) {{\n\
                 {ctor_body}\t}})\n\
                 \tif err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \treturn BAMLWrap{go_name}(h), nil\n\
                 }}\n",
                ctor_params.join(", ")
            );
        }

        // Downgrade, Equal, BAMLTypeID, BAMLCodec
        let codec_var = format!(
            "{}{}Codec",
            go_name
                .chars()
                .next()
                .map(|c| c.to_lowercase().to_string())
                .unwrap_or_default(),
            &go_name[go_name.chars().next().map_or(0, char::len_utf8)..]
        );
        let _ = writeln!(
            out,
            "// Downgrade returns a non-owning weak reference to this live {go_name}.\n\
             func (r *{go_name}) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{go_name}], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn {LIB}.NewWeakRef(wh, BAMLWrap{go_name}), nil\n\
             }}\n\n\
             // Equal reports whether r and other refer to the same live {go_name} object.\n\
             func (r *{go_name}) Equal(other *{go_name}) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.ObjectHandle.Equal(&other.ObjectHandle)\n\
             }}\n\n\
             // BAMLTypeID returns the loaded library's runtime type id for {go_name}.\n\
             func (*{go_name}) BAMLTypeID() uint32 {{ return {NATIVE}.Program.TypeID({slot}) }}\n\n\
             // BAMLCodec makes *{go_name} usable with NewListRef, NewMapRef, NewTuple2Ref, and generic calls.\n\
             func (*{go_name}) BAMLCodec() (*{LIB}.Codec[*{go_name}], error) {{ return {codec_var}, nil }}\n\n\
             var {codec_var} = &{LIB}.Codec[*{go_name}]{{\n\
             \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}) }},\n\
             \tRealizedTy: func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return p.ClassRealizedTy({slot}) }},\n\
             \tMatchesHandle: func(p *{LIB}.Program, actual *{LIB}.RealizedTy) bool {{\n\
             \t\texpected, err := p.ClassRealizedTy({slot})\n\
             \t\treturn err == nil && actual.MatchesExpected(expected)\n\
             \t}},\n\
             \tFromHandle: func(_ *{LIB}.Reader, h *{LIB}.Handle, _ *{LIB}.RealizedTy) (*{go_name}, error) {{\n\
             \t\treturn BAMLWrap{go_name}(h), nil\n\
             \t}},\n\
             \tEncode: func(w *{LIB}.Writer, v *{go_name}, _ int) {{\n\
             \t\tif v == nil {{\n\
             \t\t\tw.WriteSlotNull()\n\
             \t\t\treturn\n\
             \t\t}}\n\
             \t\tw.WriteSlotHandle(v.Handle())\n\
             \t}},\n\
             \tDecode: func(r *{LIB}.Reader, _ int) *{go_name} {{\n\
             \t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
             \t\t\tr.U8()\n\
             \t\t\treturn nil\n\
             \t\t}}\n\
             \t\treturn BAMLDecode{go_name}(r)\n\
             \t}},\n\
             }}\n"
        );

        // Field getters & setters
        let field_docs: Vec<Option<&str>> = match &self.pool[name] {
            Symbol::Class(class) => class
                .properties
                .iter()
                .map(|p| p.docstring.as_deref())
                .collect(),
            _ => Vec::new(),
        };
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
            let ret_ty = self.bridge3_go_type(fty, &owner, true);
            let in_ty = self.bridge3_go_type(fty, &owner, false);
            let dec_expr = self.decode_slot_expr(fty, &owner, "rd");
            let enc_stmt = self.encode_bridge3_slot(fty, &owner, "val", "w", 2, false);

            if let Some(Some(doc)) = field_docs.get(idx) {
                render_go_doc_comment(&mut out, &getter, Some(doc));
            }
            let _ = writeln!(
                out,
                "func (r *{go_name}) {getter}(ctx context.Context) ({ret_ty}, error) {{\n\
                 \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(rd *{LIB}.Reader) {ret_ty} {{\n\
                 \t\treturn {dec_expr}\n\
                 \t}})\n\
                 }}\n\n\
                 func (r *{go_name}) {setter}(ctx context.Context, val {in_ty}) error {{\n\
                 \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                 {enc_stmt}\t}})\n\
                 }}\n"
            );
        }

        // Zero-FFI To<Interface>() upcasts for implemented Bridge3 interfaces.
        self.render_class_interface_upcasts(&mut out, name, &go_name, &[], &fields);

        self.helpers.push_str(&out);
    }

    fn render_bridge3_generic_class(&mut self, name: &Name) {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let Symbol::Class(class) = &self.pool[name] else {
            return;
        };
        let params = class.generic_params.clone();
        let owner = name.package().clone();
        let slot = self.type_slot(name);
        let go_name = self.qual_class(name);
        let class_fqn = BamlFqn::symbol(name);
        let vars: Vec<String> = params
            .iter()
            .map(|p| {
                self.names
                    .project(
                        &class_fqn.member(p),
                        GoNameKind::ClassTypeParameter,
                        GoVisibility::Exported,
                    )
                    .identifier(&self.current_go)
                    .to_string()
            })
            .collect();
        let decl_params = format!(
            "[{}]",
            vars.iter()
                .map(|v| format!("{v} any"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let use_params = format!("[{}]", vars.join(", "));
        let inst_ty = format!("{go_name}{use_params}");
        let mut type_args = String::new();
        let mut rt_type_args = String::new();
        for var in &vars {
            let _ = write!(type_args, ", {LIB}.TypeArgOf[{var}]");
            let _ = write!(rt_type_args, ", {LIB}.RealizedTyOf[{var}]");
        }

        let mut out = String::new();
        let _ = writeln!(
            out,
            "func BAMLWrap{go_name}{decl_params}(h *{LIB}.Handle) *{inst_ty} {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{inst_ty} {{\n\
             \t\treturn &{inst_ty}{{obj: {LIB}.NewObjectHandle({NATIVE}.Program, h)}}\n\
             \t}})\n\
             }}\n\n\
             func (r *{inst_ty}) RealizedType() (*{LIB}.RealizedTy, error) {{\n\
             \tif r == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_type\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \treturn r.obj.RealizedType()\n\
             }}\n\n\
             func (r *{inst_ty}) Program() *{LIB}.Program {{\n\
             \tif r == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn r.obj.Program()\n\
             }}\n\n\
             func (r *{inst_ty}) Handle() *{LIB}.Handle {{\n\
             \tif r == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn r.obj.Handle()\n\
             }}\n\n\
             func (r *{inst_ty}) Repr(ctx context.Context) (string, error) {{\n\
             \tif r == nil {{\n\
             \t\treturn \"\", &baml_go.HandleError{{Op: \"repr\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \treturn r.obj.Repr(ctx)\n\
             }}\n\n\
             func (r *{inst_ty}) Release() {{\n\
             \tif r != nil {{\n\
             \t\tr.obj.Release()\n\
             \t}}\n\
             }}\n\n\
             func (r *{inst_ty}) Close() error {{\n\
             \tr.Release()\n\
             \treturn nil\n\
             }}\n\n\
             func (r *{inst_ty}) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{inst_ty}], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn {LIB}.NewWeakRef(wh, BAMLWrap{go_name}{use_params}), nil\n\
             }}\n\n\
             func (r *{inst_ty}) Equal(other *{inst_ty}) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.obj.Equal(&other.obj)\n\
             }}\n\n\
             func (*{inst_ty}) BAMLTypeID() uint32 {{ return {NATIVE}.Program.TypeID({slot}) }}\n\n\
             // BAMLCodec makes *{inst_ty} usable with NewListRef, NewMapRef, NewTuple2Ref, and generic calls.\n\
             func (*{inst_ty}) BAMLCodec() (*{LIB}.Codec[*{inst_ty}], error) {{\n\
             \ttyp := func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}{type_args}) }}\n\
             \trtFn := func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return {LIB}.ClassRealizedTyFromCodecs(p, {slot}{rt_type_args}) }}\n\
             \treturn &{LIB}.Codec[*{inst_ty}]{{\n\
             \t\tType: typ,\n\
             \t\tRealizedTy: rtFn,\n\
             \t\tMatchesHandle: func(p *{LIB}.Program, actual *{LIB}.RealizedTy) bool {{\n\
             \t\t\texpected, err := rtFn(p)\n\
             \t\t\treturn err == nil && actual.MatchesExpected(expected)\n\
             \t\t}},\n\
             \t\tFromHandle: func(_ *{LIB}.Reader, h *{LIB}.Handle, _ *{LIB}.RealizedTy) (*{inst_ty}, error) {{\n\
             \t\t\treturn BAMLWrap{go_name}{use_params}(h), nil\n\
             \t\t}},\n\
             \t\tEncode: func(w *{LIB}.Writer, v *{inst_ty}, _ int) {{\n\
             \t\t\tif v == nil {{\n\
             \t\t\t\tw.WriteSlotNull()\n\
             \t\t\t\treturn\n\
             \t\t\t}}\n\
             \t\t\tw.WriteSlotHandle(v.Handle())\n\
             \t\t}},\n\
             \t\tDecode: func(r *{LIB}.Reader, _ int) *{inst_ty} {{\n\
             \t\t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
             \t\t\t\tr.U8()\n\
             \t\t\t\treturn nil\n\
             \t\t\t}}\n\
             \t\t\texpected, err := rtFn(r.Program())\n\
             \t\t\tif err != nil {{\n\
             \t\t\t\tr.Fail(err)\n\
             \t\t\t\treturn nil\n\
             \t\t\t}}\n\
             \t\t\th, _ := r.ReadSlotRefHandleTyped({LIB}.HandleKindInstance, expected)\n\
             \t\t\tif r.Err() != nil || h == nil {{\n\
             \t\t\t\treturn nil\n\
             \t\t\t}}\n\
             \t\t\treturn BAMLWrap{go_name}{use_params}(h)\n\
             \t\t}},\n\
             \t}}, nil\n\
             }}\n"
        );

        // NewBox[T](ctx, fields...) + getters/setters using Encode/Decode codecs
        let prev_scope = self.set_class_type_scope(name);
        let fields = self.class_fields(name);
        let field_count = fields.len();
        let all_fields_supported = fields.iter().all(|(_, _, fty, _)| {
            let mut visiting = BTreeSet::new();
            supported(
                fty,
                self.pool,
                self.projection,
                self.bridge3_interfaces,
                &mut visiting,
            )
            .is_ok()
        });
        if class.constructible && all_fields_supported {
            let ctor_name = self
                .names
                .project(
                    &BamlFqn::symbol(name),
                    GoNameKind::ClassConstructor,
                    GoVisibility::Exported,
                )
                .identifier(&self.current_go)
                .to_string();
            let mut ctor_params = vec!["ctx context.Context".to_string()];
            let mut ctor_body = String::new();
            let mut type_var_samples: BTreeMap<String, String> = BTreeMap::new();
            for (idx, (_, go_field, fty, _)) in fields.iter().enumerate() {
                let pname = format!("arg{idx}_{}", go_field.to_lowercase());
                let pty = self.go_type(fty, &owner);
                if matches!(fty, GoTy::TypeVar(_)) {
                    type_var_samples
                        .entry(pty.clone())
                        .or_insert_with(|| pname.clone());
                }
                ctor_params.push(format!("{pname} {pty}"));
                ctor_body.push_str(
                    &self
                        .encode_slot_stmt(fty, &owner, &pname, "0", 2)
                        .replace('\u{1}', ""),
                );
            }
            let mut ctor_type_args = String::new();
            for var in &vars {
                if let Some(sample) = type_var_samples.get(var) {
                    let _ = write!(
                        ctor_type_args,
                        ", func(p *{LIB}.Program) (any, error) {{ return {LIB}.TypeArgOfValue[{var}](p, {sample}) }}"
                    );
                } else {
                    let _ = write!(ctor_type_args, ", {LIB}.TypeArgOf[{var}]");
                }
            }
            let _ = writeln!(
                out,
                "// {ctor_name} allocates a live {inst_ty} on the BAML heap.\n\
                 func {ctor_name}{decl_params}({}) (*{inst_ty}, error) {{\n\
                 \tif err := {NATIVE}.Program.Ensure(); err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \tdesc, err := {LIB}.ClassType({NATIVE}.Program, {slot}{ctor_type_args})\n\
                 \tif err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \ttypeJSON, err := {LIB}.MarshalTypeJSON(desc)\n\
                 \tif err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \th, err := {LIB}.AllocTypedContainer(ctx, {NATIVE}.Program, typeJSON, {field_count}, func(w *{LIB}.Writer) {{\n\
                 {ctor_body}\t}})\n\
                 \tif err != nil {{\n\
                 \t\treturn nil, err\n\
                 \t}}\n\
                 \treturn BAMLWrap{go_name}{use_params}(h), nil\n\
                 }}\n",
                ctor_params.join(", ")
            );
        }
        for (idx, (_, go_field, fty, _)) in fields.iter().enumerate() {
            let mut visiting = BTreeSet::new();
            if supported(
                fty,
                self.pool,
                self.projection,
                self.bridge3_interfaces,
                &mut visiting,
            )
            .is_err()
            {
                continue;
            }
            let getter = if collides_with_ref_method(go_field) {
                format!("{go_field}Field")
            } else {
                go_field.clone()
            };
            let setter = format!("Set{go_field}");
            let in_go = self.go_type(fty, &owner);
            let ret_go = match fty {
                GoTy::Function(key) => self.returned_callback_go_type(key, &owner),
                GoTy::Optional(inner) => match inner.as_ref() {
                    GoTy::Function(key) => {
                        format!("*{}", self.returned_callback_go_type(key, &owner))
                    }
                    _ => in_go.clone(),
                },
                _ => in_go.clone(),
            };
            let dec = self
                .decode_value_slot_expr_inner(fty, &owner, "0", true)
                .replace("\u{1}r", "rd");
            let enc = self
                .encode_slot_stmt(fty, &owner, "val", "0", 2)
                .replace("\u{1}w", "w");
            let _ = writeln!(
                out,
                "func (r *{inst_ty}) {getter}(ctx context.Context) ({ret_go}, error) {{\n\
                 \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(rd *{LIB}.Reader) {ret_go} {{\n\
                 \t\treturn {dec}\n\
                 \t}})\n\
                 }}\n\n\
                 func (r *{inst_ty}) {setter}(ctx context.Context, val {in_go}) error {{\n\
                 \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                 {enc}\t}})\n\
                 }}\n"
            );
        }
        // Zero-FFI To<Interface>() upcasts for implemented Bridge3 interfaces.
        self.render_class_interface_upcasts(&mut out, name, &inst_ty, &params, &fields);

        self.restore_type_scope(prev_scope);
        self.helpers.push_str(&out);
    }

    fn render_class_interface_upcasts(
        &mut self,
        out: &mut String,
        class_name: &Name,
        receiver_ty: &str,
        class_params: &[BaseName],
        fields: &[(String, String, GoTy, bool)],
    ) {
        let owner = class_name.package().clone();
        let mut taken: BTreeSet<String> = fields
            .iter()
            .flat_map(|(_, go_field, _, _)| {
                let getter = if collides_with_ref_method(go_field) {
                    format!("{go_field}Field")
                } else {
                    go_field.clone()
                };
                vec![getter, format!("Set{go_field}")]
            })
            .collect();
        let imps: Vec<(Name, BaseName, Vec<Ty>, Vec<Ty>)> =
            crate::projections::class_implementations(self.pool)
                .into_iter()
                .filter(|imp| {
                    imp.class_name == class_name
                        && self.bridge3_interface_has_handle_ty(imp.interface_name)
                })
                .filter_map(|imp| {
                    let Ty::Class(_, for_args) = &imp.implementation.for_ty else {
                        return None;
                    };
                    Some((
                        imp.interface_name.clone(),
                        imp.as_member.clone(),
                        for_args.to_vec(),
                        imp.implementation.interface_args.clone(),
                    ))
                })
                .collect();

        for (iface_name, as_member, for_args, iface_args) in imps {
            if iface_name.package() != class_name.package()
                && crate::interface_pkg_depends_on(
                    self.pool,
                    iface_name.package(),
                    class_name.package(),
                )
            {
                continue;
            }
            let mut rename: std::collections::HashMap<BaseName, BaseName> =
                std::collections::HashMap::new();
            if !class_params.is_empty() {
                if for_args.len() != class_params.len() {
                    continue;
                }
                let mut ok = true;
                for (arg, class_param) in for_args.iter().zip(class_params.iter()) {
                    if let Ty::TypeVar(var) = arg {
                        rename.insert(var.name().clone(), class_param.clone());
                    } else {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
            }
            let projected_args: Vec<GoTy> = iface_args
                .iter()
                .map(|a| {
                    let renamed = rename_ty_vars_simple(a, &rename);
                    self.projection.project(&renamed)
                })
                .collect();
            let args_ok = projected_args.iter().all(|a| {
                let mut visiting = BTreeSet::new();
                supported(
                    a,
                    self.pool,
                    self.projection,
                    self.bridge3_interfaces,
                    &mut visiting,
                )
                .is_ok()
            });
            if !args_ok {
                continue;
            }
            let suffix = as_member
                .as_str()
                .strip_prefix("as_")
                .unwrap_or(as_member.as_str());
            let mut method_name = format!("To{}", crate::native::upper_camel(suffix));
            while collides_with_ref_method(&method_name) || !taken.insert(method_name.clone()) {
                method_name.push('_');
            }
            let iface_go = self.qual_interface(&iface_name);
            let pkg_prefix = self.qual_pkg_prefix(iface_name.package());
            let iface_unq = iface_go.rsplit('.').next().unwrap_or(&iface_go).to_string();
            let (ret_ty, wrap_call) = if projected_args.is_empty() {
                (
                    format!("*{iface_go}"),
                    format!("{pkg_prefix}BAMLWrap{iface_unq}(r.Handle())"),
                )
            } else {
                let arg_gos: Vec<String> = projected_args
                    .iter()
                    .map(|a| self.go_type(a, &owner))
                    .collect();
                let arg_list = arg_gos.join(", ");
                (
                    format!("*{iface_go}[{arg_list}]"),
                    format!("{pkg_prefix}BAMLWrap{iface_unq}[{arg_list}](r.Handle())"),
                )
            };
            let _ = writeln!(
                out,
                "// {method_name} upcasts this live handle to the BAML interface {ret_ty} (zero FFI).\n\
                 func (r *{receiver_ty}) {method_name}() {ret_ty} {{\n\
                 \tif r == nil {{\n\
                 \t\treturn nil\n\
                 \t}}\n\
                 \treturn {wrap_call}\n\
                 }}\n"
            );
        }
    }

    #[allow(clippy::too_many_lines)]
    fn render_bridge3_interface(&mut self, name: &Name) {
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let Some(Symbol::Interface(iface)) = self.pool.get(name) else {
            return;
        };
        let params = iface.generic_params.clone();
        let self_param = iface.self_param.clone();
        let fields_src = iface.fields.clone();
        let methods_src = iface.methods.clone();
        let requires_src = iface.requires.clone();
        let owner = name.package().clone();
        let slot = self.type_slot(name);
        let go_name = self.qual_interface(name);
        let iface_fqn = BamlFqn::symbol(name);
        let is_generic = !params.is_empty();

        let vars: Vec<String> = params
            .iter()
            .map(|p| {
                self.names
                    .project(
                        &iface_fqn.member(p),
                        GoNameKind::ClassTypeParameter,
                        GoVisibility::Exported,
                    )
                    .identifier(&self.current_go)
                    .to_string()
            })
            .collect();
        let decl_params = if is_generic {
            format!(
                "[{}]",
                vars.iter()
                    .map(|v| format!("{v} any"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            String::new()
        };
        let use_params = if is_generic {
            format!("[{}]", vars.join(", "))
        } else {
            String::new()
        };
        let inst_ty = format!("{go_name}{use_params}");
        let mut type_args = String::new();
        let mut rt_type_args = String::new();
        for var in &vars {
            let _ = write!(type_args, ", {LIB}.TypeArgOf[{var}]");
            let _ = write!(rt_type_args, ", {LIB}.RealizedTyOf[{var}]");
        }

        let mut out = String::new();

        let _ = writeln!(
            out,
            "func BAMLWrap{go_name}{decl_params}(h *{LIB}.Handle) *{inst_ty} {{\n\
             \tif h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn {LIB}.InternWrapper(h, func(h *{LIB}.Handle) *{inst_ty} {{\n\
             \t\treturn &{inst_ty}{{obj: {LIB}.NewObjectHandle({NATIVE}.Program, h)}}\n\
             \t}})\n\
             }}\n\n\
             func BAMLDecode{go_name}{decl_params}(r *{LIB}.Reader) *{inst_ty} {{\n\
             \ttypeJSON, err := {LIB}.InterfaceTypeJSON(r.Program(), {slot}{type_args})\n\
             \tif err != nil {{\n\
             \t\tr.Fail(err)\n\
             \t\treturn nil\n\
             \t}}\n\
             \th, _ := r.ReadSlotRefInterface(typeJSON)\n\
             \tif r.Err() != nil || h == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn BAMLWrap{go_name}{use_params}(h)\n\
             }}\n"
        );
        if !is_generic {
            let _ = writeln!(
                out,
                "func (r *{go_name}) BAMLEncode{go_name}Slot(w *{LIB}.Writer) {{\n\
                 \tif r == nil {{\n\
                 \t\tw.Failf(\"nil *{go_name}\")\n\
                 \t\treturn\n\
                 \t}}\n\
                 \tw.WriteSlotHandle(r.Handle())\n\
                 }}\n"
            );
        }

        let _ = writeln!(
            out,
            "func (r *{inst_ty}) RealizedType() (*{LIB}.RealizedTy, error) {{\n\
             \tif r == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_type\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \treturn r.obj.RealizedType()\n\
             }}\n\n\
             func (r *{inst_ty}) Program() *{LIB}.Program {{\n\
             \tif r == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn r.obj.Program()\n\
             }}\n\n\
             func (r *{inst_ty}) Handle() *{LIB}.Handle {{\n\
             \tif r == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn r.obj.Handle()\n\
             }}\n\n\
             func (r *{inst_ty}) Repr(ctx context.Context) (string, error) {{\n\
             \tif r == nil {{\n\
             \t\treturn \"\", &baml_go.HandleError{{Op: \"repr\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \treturn r.obj.Repr(ctx)\n\
             }}\n\n\
             func (r *{inst_ty}) Release() {{\n\
             \tif r != nil {{\n\
             \t\tr.obj.Release()\n\
             \t}}\n\
             }}\n\n\
             func (r *{inst_ty}) Close() error {{\n\
             \tr.Release()\n\
             \treturn nil\n\
             }}\n\n\
             func (r *{inst_ty}) Downgrade(ctx context.Context) (*{LIB}.WeakRef[*{inst_ty}], error) {{\n\
             \tif r == nil || r.Handle() == nil || r.Program() == nil {{\n\
             \t\treturn nil, &baml_go.HandleError{{Op: \"handle_downgrade\", Code: 5, Sentinel: baml_go.ErrStaleHandle}}\n\
             \t}}\n\
             \twh, err := r.Program().Library().Downgrade(ctx, r.Handle())\n\
             \tif err != nil {{\n\
             \t\treturn nil, err\n\
             \t}}\n\
             \treturn {LIB}.NewWeakRef(wh, BAMLWrap{go_name}{use_params}), nil\n\
             }}\n\n\
             func (r *{inst_ty}) Equal(other *{inst_ty}) bool {{\n\
             \tif r == nil || other == nil {{\n\
             \t\treturn r == other\n\
             \t}}\n\
             \treturn r.obj.Equal(&other.obj)\n\
             }}\n\n\
             func (*{inst_ty}) BAMLTypeID() uint32 {{ return {NATIVE}.Program.TypeID({slot}) }}\n\n\
             // BAMLCodec makes *{inst_ty} usable with NewListRef, NewMapRef, NewTuple2Ref, Downcast, and generic calls.\n\
             func (*{inst_ty}) BAMLCodec() (*{LIB}.Codec[*{inst_ty}], error) {{\n\
             \ttyp := func(p *{LIB}.Program) (any, error) {{ return {LIB}.InterfaceType(p, {slot}{type_args}) }}\n\
             \trtFn := func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return {LIB}.InterfaceRealizedTyFromCodecs(p, {slot}{rt_type_args}) }}\n\
             \treturn &{LIB}.Codec[*{inst_ty}]{{\n\
             \t\tType: typ,\n\
             \t\tRealizedTy: rtFn,\n\
             \t\tIsInterface: true,\n\
             \t\tMatchesHandleID: func(p *{LIB}.Program, hid uint64, rtid uint32, _ *{LIB}.RealizedTy) bool {{\n\
             \t\t\ttypeJSON, err := {LIB}.InterfaceTypeJSON(p, {slot}{type_args})\n\
             \t\t\tif err != nil {{\n\
             \t\t\t\treturn false\n\
             \t\t\t}}\n\
             \t\t\tok, err := p.HandleIsType(hid, rtid, typeJSON)\n\
             \t\t\treturn err == nil && ok\n\
             \t\t}},\n\
             \t\tFromHandle: func(_ *{LIB}.Reader, h *{LIB}.Handle, _ *{LIB}.RealizedTy) (*{inst_ty}, error) {{\n\
             \t\t\treturn BAMLWrap{go_name}{use_params}(h), nil\n\
             \t\t}},\n\
             \t\tEncode: func(w *{LIB}.Writer, v *{inst_ty}, _ int) {{\n\
             \t\t\tif v == nil {{\n\
             \t\t\t\tw.WriteSlotNull()\n\
             \t\t\t\treturn\n\
             \t\t\t}}\n\
             \t\t\tw.WriteSlotHandle(v.Handle())\n\
             \t\t}},\n\
             \t\tDecode: func(r *{LIB}.Reader, _ int) *{inst_ty} {{\n\
             \t\t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
             \t\t\t\tr.U8()\n\
             \t\t\t\treturn nil\n\
             \t\t\t}}\n\
             \t\t\treturn BAMLDecode{go_name}{use_params}(r)\n\
             \t\t}},\n\
             \t}}, nil\n\
             }}\n"
        );

        let prev_scope = self.set_class_type_scope(name);
        let mut taken_methods = BTreeSet::new();

        for (idx, field) in fields_src.iter().enumerate() {
            let fty = self.projection.project(&field.ty);
            let mut fvars = Vec::new();
            crate::native::type_vars_of(&fty, &mut fvars);
            if !fvars.iter().all(|v| params.contains(v)) {
                continue;
            }
            let mut visiting = BTreeSet::new();
            if supported(
                &fty,
                self.pool,
                self.projection,
                self.bridge3_interfaces,
                &mut visiting,
            )
            .is_err()
            {
                continue;
            }
            let go_field = self
                .names
                .project(
                    &iface_fqn.member(&field.name),
                    GoNameKind::Field,
                    GoVisibility::Exported,
                )
                .identifier(&self.current_go)
                .to_string();
            let getter = if collides_with_ref_method(&go_field) {
                format!("{go_field}Field")
            } else {
                go_field.clone()
            };
            let setter = format!("Set{go_field}");
            taken_methods.insert(getter.clone());
            taken_methods.insert(setter.clone());

            let (ret_go, in_go, dec, enc) = if !is_generic && self.bridge3_ty_supported(&fty) {
                let rty = self.bridge3_go_type(&fty, &owner, true);
                let ity = self.bridge3_go_type(&fty, &owner, false);
                let d = self.decode_slot_expr(&fty, &owner, "rd");
                let e = self.encode_bridge3_slot(&fty, &owner, "val", "w", 2, false);
                (rty, ity, d, e)
            } else {
                let ity = self.go_type(&fty, &owner);
                let rty = match &fty {
                    GoTy::Function(key) => self.returned_callback_go_type(key, &owner),
                    GoTy::Optional(inner) => match inner.as_ref() {
                        GoTy::Function(key) => {
                            format!("*{}", self.returned_callback_go_type(key, &owner))
                        }
                        _ => ity.clone(),
                    },
                    _ => ity.clone(),
                };
                let d = self
                    .decode_value_slot_expr_inner(&fty, &owner, "0", true)
                    .replace("\u{1}r", "rd");
                let e = self
                    .encode_slot_stmt(&fty, &owner, "val", "0", 2)
                    .replace("\u{1}w", "w");
                (rty, ity, d, e)
            };
            render_go_doc_comment(&mut out, &getter, field.docstring.as_deref());
            let _ = writeln!(
                out,
                "func (r *{inst_ty}) {getter}(ctx context.Context) ({ret_go}, error) {{\n\
                 \treturn {LIB}.ReadClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(rd *{LIB}.Reader) {ret_go} {{\n\
                 \t\treturn {dec}\n\
                 \t}})\n\
                 }}\n\n\
                 func (r *{inst_ty}) {setter}(ctx context.Context, val {in_go}) error {{\n\
                 \treturn {LIB}.WriteClassField(ctx, r.Program(), r.Handle(), {slot}, {idx}, func(w *{LIB}.Writer) {{\n\
                 {enc}\t}})\n\
                 }}\n"
            );
        }

        let self_iface_ty = GoTy::Interface(
            name.clone(),
            params
                .iter()
                .cloned()
                .map(GoTy::TypeVar)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        for method in &methods_src {
            if !method.is_instance || !method.function.generic_params.is_empty() {
                continue;
            }
            if method_mentions_self_param(&method.function, &self_param) {
                continue;
            }
            let func = &method.function;
            let mut m_ok = true;
            let mut m_arg_tys = Vec::new();
            for arg in &func.arguments {
                let pty = self.projection.project(&arg.ty);
                let mut tvars = Vec::new();
                crate::native::type_vars_of(&pty, &mut tvars);
                let mut visiting = BTreeSet::new();
                if !tvars.iter().all(|v| params.contains(v))
                    || supported(
                        &pty,
                        self.pool,
                        self.projection,
                        self.bridge3_interfaces,
                        &mut visiting,
                    )
                    .is_err()
                {
                    m_ok = false;
                    break;
                }
                m_arg_tys.push(pty);
            }
            if !m_ok {
                continue;
            }
            let only_error = function_returns_only_error(&func.return_type);
            let ret_pty = if only_error {
                None
            } else {
                let pty = self.projection.project(&func.return_type);
                let mut tvars = Vec::new();
                crate::native::type_vars_of(&pty, &mut tvars);
                let mut visiting = BTreeSet::new();
                if !tvars.iter().all(|v| params.contains(v))
                    || supported(
                        &pty,
                        self.pool,
                        self.projection,
                        self.bridge3_interfaces,
                        &mut visiting,
                    )
                    .is_err()
                {
                    continue;
                }
                Some(pty)
            };

            let fn_idx = self.funcs.len();
            let virtual_desc_name = format!("<dyn {}>.{}", describe_name(name), func.name);
            let mut reached = Vec::new();
            let mut visited = BTreeSet::new();
            self.reach(&self_iface_ty, &mut visited, &mut reached);
            let mut m_params_keys = vec![self.described_key(&self_iface_ty)];
            for pty in &m_arg_tys {
                self.reach(pty, &mut visited, &mut reached);
                m_params_keys.push(self.described_key(pty));
            }
            let ret_key = if matches!(func.return_type, Ty::Never) {
                "never".to_string()
            } else if func.return_type.is_unit() {
                "null".to_string()
            } else if let Some(pty) = &ret_pty {
                self.reach(pty, &mut visited, &mut reached);
                self.described_key(pty)
            } else {
                "null".to_string()
            };
            reached.sort_unstable();
            self.funcs.push(FuncOut {
                interface: None,
                owner: None,
                name: virtual_desc_name.clone(),
                params: m_params_keys,
                returns: ret_key,
                types: reached,
                param_names: std::iter::once("self".to_string())
                    .chain(func.arguments.iter().map(|a| a.name.to_string()))
                    .collect(),
                defaulted: std::iter::once(false)
                    .chain(func.arguments.iter().map(|a| a.default.is_some()))
                    .collect(),
            });

            let method_fqn = iface_fqn.member(&func.name);
            let mut m_go_name = self
                .names
                .project(&method_fqn, GoNameKind::Method, GoVisibility::Exported)
                .identifier(&self.current_go)
                .to_string();
            if collides_with_ref_method(&m_go_name) || taken_methods.contains(&m_go_name) {
                m_go_name = format!("{m_go_name}Method");
                while collides_with_ref_method(&m_go_name) || taken_methods.contains(&m_go_name) {
                    m_go_name.push('_');
                }
            }
            taken_methods.insert(m_go_name.clone());

            let mut sig_params = vec!["ctx_ context.Context".to_string()];
            let mut arg_names = Vec::new();
            for (arg, pty) in func.arguments.iter().zip(&m_arg_tys) {
                let pname = self
                    .names
                    .try_project(
                        &method_fqn.member(&arg.name),
                        GoNameKind::Parameter,
                        GoVisibility::Exported,
                    )
                    .map_or_else(
                        || format!("arg_{}", arg.name),
                        |n| n.identifier(&self.current_go).to_string(),
                    );
                let p_go = if !is_generic && self.bridge3_ty_supported(pty) {
                    self.bridge3_go_type(pty, &owner, false)
                } else {
                    self.go_type(pty, &owner)
                };
                sig_params.push(format!("{pname} {p_go}"));
                arg_names.push(pname);
            }
            sig_params.push("options_ ...baml_go.CallOption".to_string());

            let ret_go_ty = ret_pty.as_ref().map(|pty| {
                if !is_generic && self.bridge3_ty_supported(pty) {
                    self.bridge3_go_type(pty, &owner, true)
                } else {
                    match pty {
                        GoTy::Function(key) => self.returned_callback_go_type(key, &owner),
                        _ => self.go_type(pty, &owner),
                    }
                }
            });
            let returns_sig = match &ret_go_ty {
                None => "error".to_string(),
                Some(ty) => format!("({ty}, error)"),
            };
            let fail = |err: &str| {
                if ret_go_ty.is_some() {
                    format!("return zero_, {err}")
                } else {
                    format!("return {err}")
                }
            };

            let mut m_out = String::new();
            render_go_doc_comment(&mut m_out, &m_go_name, func.docstring.as_deref());
            let _ = writeln!(
                m_out,
                "func (receiver_ *{inst_ty}) {m_go_name}({}) {returns_sig} {{",
                sig_params.join(", ")
            );
            if let Some(ty) = &ret_go_ty {
                let _ = writeln!(m_out, "\tvar zero_ {ty}");
            }
            let _ = writeln!(
                m_out,
                "\tif receiver_ == nil {{\n\t\t{}\n\t}}",
                fail(
                    "&baml_go.HandleError{Op: \"virtual_call\", Code: 5, Sentinel: baml_go.ErrStaleHandle}"
                )
            );
            if is_generic {
                let mut targs = Vec::new();
                for (p, v) in params.iter().zip(&vars) {
                    let baml = p.as_str();
                    targs.push(format!("{LIB}.TypeArgFor[{v}]({baml:?})"));
                }
                let _ = writeln!(
                    m_out,
                    "\t_, timeout_, cancel_, typeArgs_, err_ := baml_go.NativeGenericCallOptions({virtual_desc_name:?}, options_)\n\
                     \tif err_ != nil {{\n\t\t{}\n\t}}\n\
                     \tinst_, err_ := {LIB}.InstanceOf[func({})]({NATIVE}.Program, {fn_idx}, typeArgs_, {})\n\
                     \tif err_ != nil {{\n\t\t{}\n\t}}\n\
                     \tcall_, err_ := {NATIVE}.Program.BeginInstance(ctx_, inst_, timeout_, cancel_...)\n\
                     \tif err_ != nil {{\n\t\t{}\n\t}}",
                    fail("err_"),
                    vars.join(", "),
                    targs.join(", "),
                    fail("err_"),
                    fail("err_")
                );
            } else {
                let _ = writeln!(
                    m_out,
                    "\t_, timeout_, cancel_, err_ := baml_go.NativeCallOptions({virtual_desc_name:?}, options_)\n\
                     \tif err_ != nil {{\n\t\t{}\n\t}}\n\
                     \tcall_, err_ := {NATIVE}.Program.Begin(ctx_, {fn_idx}, timeout_, cancel_...)\n\
                     \tif err_ != nil {{\n\t\t{}\n\t}}",
                    fail("err_"),
                    fail("err_")
                );
            }
            let total_args = 1 + func.arguments.len();
            let _ = writeln!(
                m_out,
                "\tw_ := call_.Writer()\n\tw_.U32({total_args})\n\tw_.Arg(\"self\")\n\tw_.WriteSlotHandle(receiver_.Handle())"
            );
            for ((arg, pty), pname) in func.arguments.iter().zip(&m_arg_tys).zip(&arg_names) {
                let _ = writeln!(m_out, "\tw_.Arg({:?})", arg.name.as_str());
                if !is_generic && self.bridge3_ty_supported(pty) {
                    m_out.push_str(&self.encode_bridge3_slot(pty, &owner, pname, "w_", 1, false));
                } else {
                    m_out.push_str(
                        &self
                            .encode_slot_stmt(pty, &owner, pname, "0", 1)
                            .replace("\u{1}w", "w_"),
                    );
                }
            }
            let _ = writeln!(
                m_out,
                "\tr_, err_ := call_.Run()\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
            if func.return_type.is_unit() {
                m_out.push_str("\tr_.ReadSlotNull()\n\treturn call_.End()\n}\n\n");
            } else if matches!(func.return_type, Ty::Never) {
                let _ = writeln!(
                    m_out,
                    "\tif err_ := call_.End(); err_ != nil {{\n\t\treturn err_\n\t}}\n\treturn baml_go.UnexpectedNeverReturn({virtual_desc_name:?})\n}}\n"
                );
            } else if let Some(pty) = &ret_pty {
                let dec_expr = if !is_generic && self.bridge3_ty_supported(pty) {
                    self.decode_slot_expr(pty, &owner, "r_")
                } else {
                    self.decode_value_slot_expr(pty, &owner, "0")
                        .replace("\u{1}r", "r_")
                };
                let _ = writeln!(
                    m_out,
                    "\tres_ := {dec_expr}\n\tif err_ := call_.End(); err_ != nil {{\n\t\t{}\n\t}}\n\treturn res_, nil\n}}\n",
                    fail("err_")
                );
            }
            out.push_str(&m_out);
        }

        for req in &requires_src {
            if !self.bridge3_interface_has_handle_ty(&req.name) {
                continue;
            }
            if req.name.package() != name.package()
                && crate::interface_pkg_depends_on(self.pool, req.name.package(), name.package())
            {
                continue;
            }
            let req_args: Vec<GoTy> = req
                .args
                .iter()
                .map(|a| self.projection.project(a))
                .collect();
            let args_ok = req_args.iter().all(|a| {
                let mut tvars = Vec::new();
                crate::native::type_vars_of(a, &mut tvars);
                let mut visiting = BTreeSet::new();
                tvars.iter().all(|v| params.contains(v))
                    && supported(
                        a,
                        self.pool,
                        self.projection,
                        self.bridge3_interfaces,
                        &mut visiting,
                    )
                    .is_ok()
            });
            if !args_ok {
                continue;
            }
            let mut mname = format!("To{}", crate::native::upper_camel(req.name.name().as_str()));
            while collides_with_ref_method(&mname) || !taken_methods.insert(mname.clone()) {
                mname.push('_');
            }
            let super_go = self.qual_interface(&req.name);
            let pkg_prefix = self.qual_pkg_prefix(req.name.package());
            let super_unq = super_go.rsplit('.').next().unwrap_or(&super_go).to_string();
            let (ret_ty, wrap_call) = if req_args.is_empty() {
                (
                    format!("*{super_go}"),
                    format!("{pkg_prefix}BAMLWrap{super_unq}(r.Handle())"),
                )
            } else {
                let arg_gos: Vec<String> =
                    req_args.iter().map(|a| self.go_type(a, &owner)).collect();
                let arg_list = arg_gos.join(", ");
                (
                    format!("*{super_go}[{arg_list}]"),
                    format!("{pkg_prefix}BAMLWrap{super_unq}[{arg_list}](r.Handle())"),
                )
            };
            let _ = writeln!(
                out,
                "// {mname} upcasts this live handle to required superinterface {ret_ty} (zero FFI).\n\
                 func (r *{inst_ty}) {mname}() {ret_ty} {{\n\
                 \tif r == nil {{\n\
                 \t\treturn nil\n\
                 \t}}\n\
                 \treturn {wrap_call}\n\
                 }}\n"
            );
        }

        self.restore_type_scope(prev_scope);
        self.helpers.push_str(&out);
    }

    pub(crate) fn render_bridge3_union(&mut self, owner: &BaseName, key: &GoUnionKey) {
        let union_go = self.qual_union(owner, key);
        let unq_union = self.unq_union_name(owner, key);
        let seal = format!("isBAML{unq_union}");
        let encode_method = format!("BAMLEncode{unq_union}Slot");

        let mut out = String::new();
        let _ = writeln!(
            out,
            "// {union_go} is the closed BAML union interface.\n\
             type {union_go} interface {{\n\
             \t{seal}()\n\
             \t{encode_method}(w *{LIB}.Writer)\n\
             }}\n"
        );

        let union_names = self.names.union(owner, key);
        let arm_infos: Vec<(GoTy, String, String)> = key
            .members()
            .iter()
            .map(|m| {
                let arm = union_names.arm(m);
                let wrapper = arm.wrapper().identifier(&self.current_go).to_string();
                let ctor = arm.constructor().identifier(&self.current_go).to_string();
                (m.clone(), wrapper, ctor)
            })
            .collect();

        let mut codec_member_types = Vec::new();
        let mut all_arms_codec_typable = true;

        for (member, wrapper, ctor) in &arm_infos {
            let is_local_class = matches!(
                member,
                GoTy::Class(name, args)
                    if args.is_empty()
                        && name.package() == owner
                        && self.bridge3_class_has_handle_ty(name)
            );
            let is_local_interface = matches!(
                member,
                GoTy::Interface(name, args)
                    if args.is_empty()
                        && name.package() == owner
                        && self.bridge3_interface_has_handle_ty(name)
            );
            let member_go = self.bridge3_go_type(member, owner, true);

            if is_local_class {
                let GoTy::Class(name, _) = member else {
                    unreachable!()
                };
                let cls_go = self.qual_class(name);
                let _ = writeln!(
                    out,
                    "func (*{cls_go}) {seal}() {{}}\n\
                     func (r *{cls_go}) {encode_method}(w *{LIB}.Writer) {{ r.BAMLEncode{cls_go}Slot(w) }}\n\
                     func {ctor}(v *{cls_go}) {union_go} {{ return v }}\n"
                );
            } else if is_local_interface {
                let GoTy::Interface(name, _) = member else {
                    unreachable!()
                };
                let iface_go = self.qual_interface(name);
                let _ = writeln!(
                    out,
                    "func (*{iface_go}) {seal}() {{}}\n\
                     func (r *{iface_go}) {encode_method}(w *{LIB}.Writer) {{ r.BAMLEncode{iface_go}Slot(w) }}\n\
                     func {ctor}(v *{iface_go}) {union_go} {{ return v }}\n"
                );
            } else {
                let enc_arm = if matches!(member, GoTy::Literal(_)) {
                    let lit_val = self.literal_value(member);
                    self.encode_bridge3_slot(member, owner, &lit_val, "w", 1, true)
                } else {
                    self.encode_bridge3_slot(member, owner, "a.Value", "w", 1, true)
                };
                let _ = writeln!(
                    out,
                    "type {wrapper} struct {{ Value {member_go} }}\n\
                     func ({wrapper}) {seal}() {{}}\n\
                     func (a {wrapper}) {encode_method}(w *{LIB}.Writer) {{\n{enc_arm}}}\n"
                );
                if let GoTy::Literal(_) = member {
                    let lit_val = self.literal_value(member);
                    let _ = writeln!(
                        out,
                        "func {ctor}() {union_go} {{ return {wrapper}{{Value: {lit_val}}} }}\n"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "func {ctor}(v {member_go}) {union_go} {{ return {wrapper}{{Value: v}} }}\n"
                    );
                }
            }

            #[allow(clippy::items_after_statements)]
            // Build type descriptor for RegisterCodec[Union] only when every arm has a runtime Codec.
            fn arm_codec_typable(ty: &GoTy) -> bool {
                match ty {
                    GoTy::Int
                    | GoTy::Float
                    | GoTy::Bool
                    | GoTy::Null
                    | GoTy::String
                    | GoTy::Uint8Array
                    | GoTy::Bigint
                    | GoTy::Enum(_)
                    | GoTy::Media(_)
                    | GoTy::ReflectedType
                    | GoTy::RecursiveAlias(_) => true,
                    GoTy::Class(_, args) | GoTy::Interface(_, args) => {
                        args.iter().all(arm_codec_typable)
                    }
                    GoTy::List(inner) | GoTy::Optional(inner) | GoTy::Future { value: inner } => {
                        arm_codec_typable(inner)
                    }
                    GoTy::Map { key, value } => arm_codec_typable(key) && arm_codec_typable(value),
                    GoTy::Tuple(key) => {
                        key.slots().len() == 2 && key.slots().iter().all(arm_codec_typable)
                    }
                    GoTy::TypedUnion(key) => key.members().iter().all(arm_codec_typable),
                    _ => false,
                }
            }
            if arm_codec_typable(member) {
                codec_member_types.push(format!("{LIB}.TypeArgOf[{member_go}]"));
            } else {
                all_arms_codec_typable = false;
            }
        }

        // Emit single-switch deterministic BAMLDecode<Union>Slot + handle wrapper helper.
        let (decode_fn, has_handle_arms, handle_match_expr, handle_match_id_expr) =
            self.render_bridge3_union_decoder(owner, &union_go, &unq_union, &arm_infos);
        out.push_str(&decode_fn);

        // If this union is the body of a recursive alias (`type RecList = int | RecList[]`),
        // emit `AliasType("<qn>")` so Codec[RecList].Type terminates in O(1) without recursion!
        let rec_alias_qn: Option<String> = self.pool.iter().find_map(|(aname, sym)| {
            if aname.package() != owner {
                return None;
            }
            let Symbol::TypeAlias(alias) = sym else {
                return None;
            };
            if !alias.recursive {
                return None;
            }
            match self.projection.project(&alias.resolves_to) {
                GoTy::TypedUnion(ref k) if k == key => Some(describe_name(aname)),
                _ => None,
            }
        });

        let handle_codec_fields = if has_handle_arms {
            let matches_id_field = if let Some(id_expr) = handle_match_id_expr {
                format!(
                    "\t\tMatchesHandleID: func(p *{LIB}.Program, hid uint64, rtid uint32, actual *{LIB}.RealizedTy) bool {{\n\
                     \t\t\treturn {id_expr}\n\
                     \t\t}},\n"
                )
            } else {
                String::new()
            };
            format!(
                "\t\tMatchesHandle: func(p *{LIB}.Program, actual *{LIB}.RealizedTy) bool {{\n\
                 \t\t\treturn {handle_match_expr}\n\
                 \t\t}},\n\
                 {matches_id_field}\
                 \t\tFromHandle: func(r *{LIB}.Reader, h *{LIB}.Handle, actual *{LIB}.RealizedTy) ({union_go}, error) {{\n\
                 \t\t\treturn BAMLWrap{unq_union}Handle(r, h, actual)\n\
                 \t\t}},\n"
            )
        } else {
            String::new()
        };

        // Register flat-slot Codec[Union] so NewListRef[Billing] / NewMapRef[string, Billing] / generic calls work!
        if let Some(qn) = rec_alias_qn {
            let _ = writeln!(
                self.registrations,
                "\t{LIB}.RegisterCodec[{union_go}](&{LIB}.Codec[{union_go}]{{\n\
                 \t\tType: {LIB}.AliasType({qn:?}),\n\
                 \t\tRealizedTy: func(*{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return {LIB}.RTTypeAliasByName({qn:?}), nil }},\n\
                 {handle_codec_fields}\t\tEncode: func(w *{LIB}.Writer, v {union_go}, _ int) {{\n\
                 \t\t\tif {LIB}.IsNilInput(v) {{\n\
                 \t\t\t\tw.WriteSlotNull()\n\
                 \t\t\t\treturn\n\
                 \t\t\t}}\n\
                 \t\t\tv.{encode_method}(w)\n\
                 \t\t}},\n\
                 \t\tDecode: func(r *{LIB}.Reader, _ int) {union_go} {{\n\
                 \t\t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
                 \t\t\t\tr.U8()\n\
                 \t\t\t\treturn nil\n\
                 \t\t\t}}\n\
                 \t\t\treturn BAMLDecode{unq_union}Slot(r)\n\
                 \t\t}},\n\
                 \t}})"
            );
        } else if all_arms_codec_typable && !codec_member_types.is_empty() {
            let union_rt_expr = self.realized_ty_expr(&GoTy::TypedUnion(key.clone()), owner, "p");
            let _ = writeln!(
                self.registrations,
                "\t{LIB}.RegisterCodec[{union_go}](&{LIB}.Codec[{union_go}]{{\n\
                 \t\tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.UnionType(p, {}) }},\n\
                 \t\tRealizedTy: func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return {union_rt_expr}, nil }},\n\
                 {handle_codec_fields}\t\tEncode: func(w *{LIB}.Writer, v {union_go}, _ int) {{\n\
                 \t\t\tif {LIB}.IsNilInput(v) {{\n\
                 \t\t\t\tw.WriteSlotNull()\n\
                 \t\t\t\treturn\n\
                 \t\t\t}}\n\
                 \t\t\tv.{encode_method}(w)\n\
                 \t\t}},\n\
                 \t\tDecode: func(r *{LIB}.Reader, _ int) {union_go} {{\n\
                 \t\t\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\
                 \t\t\t\tr.U8()\n\
                 \t\t\t\treturn nil\n\
                 \t\t\t}}\n\
                 \t\t\treturn BAMLDecode{unq_union}Slot(r)\n\
                 \t\t}},\n\
                 \t}})",
                codec_member_types.join(", ")
            );
        }

        self.helpers.push_str(&out);
    }

    fn render_bridge3_union_aliases(&mut self, pkg: &BaseName, union_keys: &[GoUnionKey]) {
        let union_set: BTreeSet<&GoUnionKey> = union_keys.iter().collect();
        let mut aliases: Vec<(Name, GoUnionKey, bool)> = self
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
                match self.projection.project(&alias.resolves_to) {
                    GoTy::TypedUnion(key) if union_set.contains(&key) => {
                        Some((name.clone(), key, false))
                    }
                    GoTy::Optional(inner) => match *inner {
                        GoTy::TypedUnion(key) if union_set.contains(&key) => {
                            Some((name.clone(), key, true))
                        }
                        _ => None,
                    },
                    _ => None,
                }
            })
            .collect();
        aliases.sort_by(|a, b| a.0.cmp(&b.0));

        for (alias_name, key, _nullable) in aliases {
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
            if alias_go == union_go {
                continue;
            }
            let union_names = self.names.union(pkg, &key);
            let members: Vec<(GoTy, String, String)> = key
                .members()
                .iter()
                .map(|m| {
                    let ctor = union_names
                        .arm(m)
                        .constructor()
                        .identifier(&self.current_go)
                        .to_string();
                    let alias_ctor = self
                        .names
                        .alias_constructor(&alias_name, m)
                        .identifier(&self.current_go)
                        .to_string();
                    (m.clone(), ctor, alias_ctor)
                })
                .collect();
            let mut out = String::new();
            for (member, ctor, alias_ctor) in members {
                if matches!(member, GoTy::Literal(_)) {
                    let _ = writeln!(out, "func {alias_ctor}() {alias_go} {{ return {ctor}() }}");
                } else {
                    let m_ty = self.bridge3_go_type(&member, pkg, true);
                    let _ = writeln!(
                        out,
                        "func {alias_ctor}(v {m_ty}) {alias_go} {{ return {ctor}(v) }}"
                    );
                }
            }
            if !out.is_empty() {
                out.push('\n');
                self.helpers.push_str(&out);
            }
        }
    }

    fn render_bridge3_root_exports(&mut self) {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");

        let taken = self
            .names
            .package_declarations(&self.root_baml, &self.current_go);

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
        emit_if_free(
            "ListRef",
            &format!("type ListRef[T any] = {LIB}.ListRef[T]"),
        );
        emit_if_free(
            "OptionalListRef",
            &format!("type OptionalListRef[T any] = {LIB}.OptionalListRef[T]"),
        );
        emit_if_free(
            "NewListRef",
            &format!(
                "// NewListRef explicitly allocates a live BAML list on the heap.\n\
                 func NewListRef[T any](ctx context.Context, elems ...T) (*{LIB}.ListRef[T], error) {{\n\
                 \treturn {LIB}.AllocListRef[T](ctx, {NATIVE}.Program, elems...)\n\
                 }}"
            ),
        );
        emit_if_free(
            "NewOptionalListRef",
            &format!(
                "// NewOptionalListRef explicitly allocates a live BAML list with optional element type `T?` on the heap.\n\
                 func NewOptionalListRef[T any](ctx context.Context, elems ...T) (*{LIB}.OptionalListRef[T], error) {{\n\
                 \treturn {LIB}.AllocOptionalListRef[T](ctx, {NATIVE}.Program, elems...)\n\
                 }}"
            ),
        );
        emit_if_free(
            "MapRef",
            &format!("type MapRef[K comparable, V any] = {LIB}.MapRef[K, V]"),
        );
        emit_if_free(
            "OptionalMapRef",
            &format!("type OptionalMapRef[K comparable, V any] = {LIB}.OptionalMapRef[K, V]"),
        );
        emit_if_free(
            "NewMapRef",
            &format!(
                "// NewMapRef explicitly allocates a live BAML map on the heap from entries.\n\
                 func NewMapRef[K comparable, V any](ctx context.Context, entries ...{LIB}.MapEntry[K, V]) (*{LIB}.MapRef[K, V], error) {{\n\
                 \treturn {LIB}.AllocMapRef[K, V](ctx, {NATIVE}.Program, entries...)\n\
                 }}"
            ),
        );
        emit_if_free(
            "NewMapRefFrom",
            &format!(
                "// NewMapRefFrom explicitly allocates a live BAML map on the heap from a Go map.\n\
                 func NewMapRefFrom[K comparable, V any](ctx context.Context, m map[K]V) (*{LIB}.MapRef[K, V], error) {{\n\
                 \treturn {LIB}.AllocMapRefFrom[K, V](ctx, {NATIVE}.Program, m)\n\
                 }}"
            ),
        );
        emit_if_free(
            "NewOptionalMapRef",
            &format!(
                "// NewOptionalMapRef explicitly allocates a live BAML map with optional value type `V?` on the heap from entries.\n\
                 func NewOptionalMapRef[K comparable, V any](ctx context.Context, entries ...{LIB}.MapEntry[K, V]) (*{LIB}.OptionalMapRef[K, V], error) {{\n\
                 \treturn {LIB}.AllocOptionalMapRef[K, V](ctx, {NATIVE}.Program, entries...)\n\
                 }}"
            ),
        );
        emit_if_free(
            "NewOptionalMapRefFrom",
            &format!(
                "// NewOptionalMapRefFrom explicitly allocates a live BAML map with optional value type `V?` on the heap from a Go map.\n\
                 func NewOptionalMapRefFrom[K comparable, V any](ctx context.Context, m map[K]V) (*{LIB}.OptionalMapRef[K, V], error) {{\n\
                 \treturn {LIB}.AllocOptionalMapRefFrom[K, V](ctx, {NATIVE}.Program, m)\n\
                 }}"
            ),
        );
        emit_if_free(
            "MapEntry",
            &format!("type MapEntry[K comparable, V any] = {LIB}.MapEntry[K, V]"),
        );
        emit_if_free(
            "Tuple2Ref",
            &format!("type Tuple2Ref[T0, T1 any] = {LIB}.Tuple2Ref[T0, T1]"),
        );
        emit_if_free(
            "NewTuple2Ref",
            &format!(
                "// NewTuple2Ref explicitly allocates a live 2-element BAML tuple on the heap.\n\
                 func NewTuple2Ref[T0, T1 any](ctx context.Context, v0 T0, v1 T1) (*{LIB}.Tuple2Ref[T0, T1], error) {{\n\
                 \treturn {LIB}.AllocTuple2Ref[T0, T1](ctx, {NATIVE}.Program, v0, v1)\n\
                 }}"
            ),
        );
        emit_if_free("TupleRef", &format!("type TupleRef = {LIB}.TupleRef"));
        emit_if_free(
            "NewTupleRef",
            &format!(
                "// NewTupleRef explicitly allocates an arbitrary-arity live BAML tuple on the heap.\n\
                 func NewTupleRef(ctx context.Context, elems ...any) (*{LIB}.TupleRef, error) {{\n\
                 \treturn {LIB}.AllocTupleRef(ctx, {NATIVE}.Program, elems...)\n\
                 }}"
            ),
        );
        emit_if_free(
            "FutureRef",
            &format!("type FutureRef[T any] = {LIB}.FutureRef[T]"),
        );
        emit_if_free(
            "WeakRef",
            &format!("type WeakRef[T any] = {LIB}.WeakRef[T]"),
        );
        emit_if_free(
            "Downcast",
            &format!(
                "// Downcast attempts to downcast/cast any live handle to target handle type T\n\
                 // (e.g. Downcast[*Dog](named), Downcast[*Box[int64]](container), Downcast[*Labeled](named)).\n\
                 func Downcast[T any](src {LIB}.RefHandle) (T, bool) {{\n\
                 \treturn {LIB}.Downcast[T](src)\n\
                 }}"
            ),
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

        self.helpers.push_str(&out);
    }

    // ------------------------------------------------------------ Bridge3 functions & methods

    /// Renders a non-generic top-level function or class method using Format v7
    /// flat slots with strict handle inputs and returns.
    /// Instance methods on a `Fields` class `Foo` live directly on `*Foo`.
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

        let mut go_name = routed.go_name.identifier(&self.current_go).to_string();

        // Avoid method name collision with field getters/setters or ObjectHandle methods.
        if routed.method_syntax
            && let Some(owner) = routed.owner_name
            && self.bridge3_class_has_handle_ty(owner)
        {
            let fields = self.class_fields(owner);
            let taken: std::collections::HashSet<String> = fields
                .iter()
                .flat_map(|(_, go_field, fty, _)| {
                    if !self.bridge3_ty_supported(fty) {
                        return Vec::new();
                    }
                    let getter = if collides_with_ref_method(go_field) {
                        format!("{go_field}Field")
                    } else {
                        go_field.clone()
                    };
                    vec![getter, format!("Set{go_field}")]
                })
                .collect();
            if collides_with_ref_method(&go_name) || taken.contains(&go_name) {
                go_name = format!("{go_name}Method");
                while collides_with_ref_method(&go_name) || taken.contains(&go_name) {
                    go_name.push('_');
                }
            }
        }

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
                let surface = self.bridge3_go_type(&ty, &root, false);
                let _ = writeln!(
                    self.body,
                    "\nfunc {}(value_ {surface}) {option_type} {{\n\treturn baml_go.NativeArgument({wire:?}, {:?}, value_)\n}}",
                    setter.identifier(&self.current_go),
                    setter.wire().to_string()
                );
            }
        }

        let mut signature = vec!["ctx_ context.Context".to_string()];
        if let (Some(ty), false) = (&self_ty, routed.method_syntax) {
            signature.push(format!(
                "receiver_ {}",
                self.bridge3_go_type(ty, &root, false)
            ));
        }
        for argument in routed
            .arguments
            .iter()
            .filter(|a| a.argument.default.is_none())
        {
            let ty = self.projection.project(&argument.argument.ty);
            let surface = self.bridge3_go_type(&ty, &root, false);
            signature.push(format!(
                "{} {surface}",
                argument.go_name.identifier(&self.current_go)
            ));
        }
        signature.push(format!(
            "options_ ...{}",
            option_type.as_deref().unwrap_or("baml_go.CallOption")
        ));

        let only_error = function_returns_only_error(&function.return_type);
        let ret_go_ty = if only_error {
            None
        } else {
            let rty = self.projection.project(&function.return_type);
            Some(self.bridge3_go_type(&rty, &root, true))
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
                let rty = self.bridge3_go_type(ty, &root, false);
                format!("(receiver_ {rty}) ")
            }
            _ => String::new(),
        };

        let mut out = String::new();
        out.push('\n');
        let mut fn_notes = Vec::new();
        if function.throws.is_some() || matches!(function.return_type, Ty::Never) {
            fn_notes.push(
                "BAML failures are returned as *baml_go.BamlError values containing the BAML stack trace."
                    .to_string(),
            );
        }
        let fn_doc =
            crate::docstring_with_generated_notes(function.docstring.as_deref(), &fn_notes);
        render_go_doc_comment(&mut out, &go_name, fn_doc.as_deref());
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
            "\t_bamlCall_, err_ := {NATIVE}.Program.Begin(ctx_, {index}, _bamlTimeout_, _bamlCancel_...)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
            fail("err_")
        );

        let total_args = usize::from(self_ty.is_some()) + routed.arguments.len();
        let _ = writeln!(
            out,
            "\t\u{1}w := _bamlCall_.Writer()\n\t\u{1}w.U32({total_args})"
        );
        if let Some(ty) = &self_ty {
            out.push_str("\t\u{1}w.Arg(\"self\")\n");
            out.push_str(&self.encode_bridge3_slot(ty, &root, "receiver_", "\u{1}w", 1, false));
        }
        for argument in &routed.arguments {
            let ty = self.projection.project(&argument.argument.ty);
            let _ = writeln!(out, "\t\u{1}w.Arg({:?})", argument.argument.name.as_str());
            if argument.argument.default.is_some() {
                let surface = self.bridge3_go_type(&ty, &root, false);
                let param = argument
                    .option_setter
                    .as_ref()
                    .expect("setter")
                    .wire()
                    .to_string();
                let enc = self.encode_bridge3_slot(&ty, &root, "_bamlV_", "\u{1}w", 2, false);
                let vbind = if enc.contains("_bamlV_") {
                    "_bamlV_"
                } else {
                    "_"
                };
                let _ = writeln!(
                    out,
                    "\tif _bamlAny_, _bamlOk_ := _bamlOpts_[{param:?}]; _bamlOk_ {{\n\
                     \t\t{vbind}, _bamlTyped_ := _bamlAny_.({surface})\n\
                     \t\tif !_bamlTyped_ {{\n\
                     \t\t\t_bamlCall_.Abort()\n\
                     \t\t\t{}\n\
                     \t\t}}\n\
                     {enc}\t}} else {{\n\
                     \t\t\u{1}w.WriteSlotOmitted()\n\
                     \t}}",
                    fail(&format!(
                        "baml_go.NativeArgumentTypeError({wire:?}, {param:?}, _bamlAny_)"
                    ))
                );
            } else {
                let value = argument.go_name.identifier(&self.current_go).to_string();
                out.push_str(&self.encode_bridge3_slot(&ty, &root, &value, "\u{1}w", 1, false));
            }
        }

        let mut tail = String::new();
        if function.return_type.is_unit() {
            tail.push_str("\t\u{1}r.ReadSlotNull()\n\treturn _bamlCall_.End()\n}\n");
        } else if matches!(function.return_type, Ty::Never) {
            let _ = writeln!(
                tail,
                "\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\treturn err_\n\t}}\n\treturn baml_go.UnexpectedNeverReturn({wire:?})\n}}"
            );
        } else {
            let ty = self.projection.project(&function.return_type);
            let expr = self.decode_slot_expr(&ty, &root, "\u{1}r");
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

    // ------------------------------------------------------------ ONE flat-slot encoder (strict handles!)

    /// Encodes a Bridge3 value as ONE Format v7 flat slot.
    /// Scalars and leaves (`string`, `[]byte`, `*big.Int`, `int64`, `float64`,
    /// `bool`, enums) encode inline; heap objects (`*Class`, `*ListRef[T]`,
    /// `*MapRef[K, V]`, `*Tuple2Ref[T0, T1]`, `*TupleRef`, `*FutureRef[T]`)
    /// encode strictly as `SlotHandle` (NO implicit container allocation!).
    pub(crate) fn encode_bridge3_slot(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        val: &str,
        w: &str,
        indent: usize,
        returned_fn: bool,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match ty {
            GoTy::Int => format!("{tabs}{w}.WriteSlotInt({val})\n"),
            GoTy::Float => format!("{tabs}{w}.WriteSlotFloat({val})\n"),
            GoTy::Bool => format!("{tabs}{w}.WriteSlotBool({val})\n"),
            GoTy::Null => format!("{tabs}{w}.WriteSlotNull()\n"),
            GoTy::String => format!("{tabs}{w}.WriteSlotString({val})\n"),
            GoTy::Uint8Array => format!("{tabs}{w}.WriteSlotBytes({val})\n"),
            GoTy::Bigint => format!("{tabs}{w}.WriteSlotBigInt({val})\n"),
            GoTy::Literal(lit) => self.encode_literal_slot_stmt(lit, val, w, indent),
            GoTy::Enum(name) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!(
                    "{tabs}{w}.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {idx_fn}({w}, {val}))\n"
                )
            }
            GoTy::EnumVariant(name, variant) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                let constant = self.variant_ident(name, variant);
                format!(
                    "{tabs}if {val} != {constant} {{ {w}.FailMismatch(\"%v is not the enum variant %v\", {val}, {constant}) }} else {{ {w}.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {idx_fn}({w}, {val})) }}\n"
                )
            }
            GoTy::Class(name, args)
                if args.is_empty() && self.bridge3_class_has_handle_ty(name) =>
            {
                let cls_go = self.qual_class(name);
                let unq = cls_go.rsplit('.').next().unwrap_or(&cls_go);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil *{cls_go}\") }} else {{ {val}.BAMLEncode{unq}Slot({w}) }}\n"
                )
            }
            GoTy::Class(name, _) => {
                let cls_go = self.qual_class(name);
                format!(
                    "{tabs}if {val} == nil {{ {w}.Failf(\"nil *{cls_go}\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
                )
            }
            GoTy::Interface(name, args) => {
                let iface_go = self.qual_interface(name);
                if args.is_empty() {
                    let unq = iface_go.rsplit('.').next().unwrap_or(&iface_go);
                    format!(
                        "{tabs}if {val} == nil {{ {w}.Failf(\"nil *{iface_go}\") }} else {{ {val}.BAMLEncode{unq}Slot({w}) }}\n"
                    )
                } else {
                    format!(
                        "{tabs}if {val} == nil {{ {w}.Failf(\"nil *{iface_go}\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
                    )
                }
            }
            GoTy::Opaque(..) => {
                let owner_fn = self.opaque_owner_fn();
                format!("{tabs}{w}.WriteSlotHandle({owner_fn}({val}.BAMLInput()))\n")
            }
            GoTy::List(_) => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil *ListRef\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
            ),
            GoTy::Map { .. } => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil *MapRef\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
            ),
            GoTy::Tuple(_) => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil *TupleRef\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
            ),
            GoTy::Future { .. } => format!(
                "{tabs}if {val} == nil {{ {w}.Failf(\"nil *FutureRef\") }} else {{ {w}.WriteSlotHandle({val}.Handle()) }}\n"
            ),
            GoTy::Optional(inner) => {
                let is_nillable = self.bridge3_is_nillable(inner);
                let nil_check = if is_nillable {
                    format!("{LIB}.IsNilInput({val})")
                } else {
                    format!("{val} == nil")
                };
                let deref = if is_nillable {
                    val.to_string()
                } else {
                    format!("(*{val})")
                };
                let body =
                    self.encode_bridge3_slot(inner, owner, &deref, w, indent + 1, returned_fn);
                format!(
                    "{tabs}if {nil_check} {{\n\
                     {tabs}\t{w}.WriteSlotNull()\n\
                     {tabs}}} else {{\n\
                     {body}{tabs}}}\n"
                )
            }
            GoTy::TypedUnion(key) => {
                let u_go = self.qual_union(owner, key);
                let unq = self.unq_union_name(owner, key);
                format!(
                    "{tabs}if {LIB}.IsNilInput({val}) {{ {w}.Failf(\"nil {u_go}\") }} else {{ {val}.BAMLEncode{unq}Slot({w}) }}\n"
                )
            }
            GoTy::Function(key) => {
                let factory = self.bridge3_host_fn_factory(key, owner, returned_fn);
                format!("{tabs}{w}.WriteSlotHostFn({NATIVE}.Program, {factory}({val}))\n")
            }
            _ => self
                .encode_slot_stmt(ty, owner, val, "0", indent)
                .replace("\u{1}w", w),
        }
    }

    #[allow(clippy::unused_self)]
    fn encode_literal_slot_stmt(
        &mut self,
        lit: &GoLiteral,
        val: &str,
        w: &str,
        indent: usize,
    ) -> String {
        let tabs = "\t".repeat(indent);
        match lit {
            GoLiteral::String(s) => format!(
                "{tabs}if {val} != {s:?} {{ {w}.FailMismatch(\"expected literal %q, got %q\", {s:?}, {val}) }} else {{ {w}.WriteSlotString({val}) }}\n"
            ),
            GoLiteral::Int(i) => format!(
                "{tabs}if {val} != {i} {{ {w}.FailMismatch(\"expected literal %d, got %d\", int64({i}), {val}) }} else {{ {w}.WriteSlotInt({val}) }}\n"
            ),
            GoLiteral::Bool(b) => format!(
                "{tabs}if {val} != {b} {{ {w}.FailMismatch(\"expected literal %t, got %t\", {b}, {val}) }} else {{ {w}.WriteSlotBool({val}) }}\n"
            ),
            GoLiteral::Float(f) => format!(
                "{tabs}if {val} != baml_go.MustFloatLiteral({f:?}) {{ {w}.FailMismatch(\"expected float literal {f}\") }} else {{ {w}.WriteSlotFloat({val}) }}\n"
            ),
            GoLiteral::Bigint(n) => format!(
                "{tabs}if {val} == nil || {val}.Cmp(baml_go.MustBigIntLiteral({n:?})) != 0 {{ {w}.FailMismatch(\"expected bigint literal {n}\") }} else {{ {w}.WriteSlotBigInt({val}) }}\n"
            ),
        }
    }

    pub(crate) fn encode_map_key_slot(&mut self, key: &GoTy, val: &str, w: &str) -> String {
        match key {
            GoTy::String => format!("{LIB}.EncodeMapStringKey({w}, {val})"),
            GoTy::Enum(name) => {
                let slot = self.type_slot(name);
                let (idx_fn, _) = self.enum_codec(name);
                let idx_fn = idx_fn.replace('\u{1}', "");
                format!("{w}.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {idx_fn}({w}, {val}))")
            }
            _ => format!("{w}.WriteSlotString({val})"),
        }
    }

    pub(crate) fn decode_map_key_slot(&mut self, key: &GoTy, r: &str) -> String {
        match key {
            GoTy::String => format!("{LIB}.DecodeMapStringKey({r})"),
            GoTy::Enum(name) => {
                let (_, dec_fn) = self.enum_codec(name);
                let dec_fn = dec_fn.replace('\u{1}', "");
                format!("{dec_fn}({r})")
            }
            _ => format!("{r}.ReadSlotString()"),
        }
    }

    // ------------------------------------------------------------ ONE flat-slot decoder

    /// Decodes ONE Format v7 flat slot into the single Go type of `ty`.
    /// Used uniformly for export call returns, `field_get`, `list_get`,
    /// `map_get`, `tuple_get`, `future_await`, S7 callback args, and S8 closure returns!
    pub(crate) fn decode_slot_expr(&mut self, ty: &GoTy, owner: &BaseName, r: &str) -> String {
        match ty {
            GoTy::Int => format!("{r}.ReadSlotInt()"),
            GoTy::Float => format!("{r}.ReadSlotFloat()"),
            GoTy::Bool => format!("{r}.ReadSlotBool()"),
            GoTy::String => format!("{r}.ReadSlotString()"),
            GoTy::Uint8Array => format!("{r}.ReadSlotBytes()"),
            GoTy::Bigint => format!("{r}.ReadSlotBigInt()"),
            GoTy::Null => {
                self.runtime_import();
                format!("func() baml_go.Null {{ {r}.ReadSlotNull(); return baml_go.Null{{}} }}()")
            }
            GoTy::Literal(GoLiteral::String(s)) => {
                format!("{r}.ReadSlotStringLiteral({s:?})")
            }
            GoTy::Literal(GoLiteral::Int(i)) => {
                format!("{r}.ReadSlotIntLiteral({i})")
            }
            GoTy::Literal(GoLiteral::Bool(b)) => {
                format!("{r}.ReadSlotBoolLiteral({b})")
            }
            GoTy::Literal(GoLiteral::Float(f)) => {
                self.runtime_import();
                format!("{r}.ReadSlotFloatLiteral(baml_go.MustFloatLiteral({f:?}))")
            }
            GoTy::Literal(GoLiteral::Bigint(n)) => {
                self.runtime_import();
                format!("{r}.ReadSlotBigIntLiteral(baml_go.MustBigIntLiteral({n:?}))")
            }
            GoTy::Enum(name) => {
                let (_, dec) = self.enum_codec(name);
                let dec = dec.replace('\u{1}', "");
                format!("{dec}({r})")
            }
            GoTy::EnumVariant(name, variant) => {
                let (_, dec) = self.enum_codec(name);
                let dec = dec.replace('\u{1}', "");
                let go = self.go_type(ty, owner);
                let constant = self.variant_ident(name, variant);
                format!(
                    "func() {go} {{ x := {dec}({r}); if {r}.Err() == nil && x != {constant} {{ {r}.Failf(\"%v is not the enum variant %v\", x, {constant}) }}; return x }}()"
                )
            }
            GoTy::Class(name, args)
                if args.is_empty() && self.bridge3_class_has_handle_ty(name) =>
            {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLDecode{cls_unq}({r})")
            }
            GoTy::Class(name, args) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_go = self.qual_class(name);
                let cls_unq = cls_go.rsplit('.').next().unwrap_or_default().to_string();
                let arg_tys: Vec<String> = args
                    .iter()
                    .map(|a| self.bridge3_go_type(a, owner, true))
                    .collect();
                let arg_list = arg_tys.join(", ");
                let expected = self.realized_ty_expr(ty, owner, &format!("{NATIVE}.Program"));
                format!(
                    "func() *{cls_go}[{arg_list}] {{ h, _ := {r}.ReadSlotRefHandleTyped({LIB}.HandleKindInstance, {expected}); if {r}.Err() != nil || h == nil {{ return nil }}; return {pkg_prefix}BAMLWrap{cls_unq}[{arg_list}](h) }}()"
                )
            }
            GoTy::Interface(name, args) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let iface_unq = self
                    .qual_interface(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                if args.is_empty() {
                    format!("{pkg_prefix}BAMLDecode{iface_unq}({r})")
                } else {
                    let arg_tys: Vec<String> = args
                        .iter()
                        .map(|a| self.bridge3_go_type(a, owner, true))
                        .collect();
                    format!(
                        "{pkg_prefix}BAMLDecode{iface_unq}[{}]({r})",
                        arg_tys.join(", ")
                    )
                }
            }
            GoTy::List(inner) => {
                let ops = self.build_list_ops_expr(inner, owner);
                let wrap = if self.bridge3_optional_nillable(inner).is_some() {
                    "WrapOptionalListRef"
                } else {
                    "WrapListRef"
                };
                format!(
                    "{LIB}.{wrap}({NATIVE}.Program, {r}.ReadSlotRefHandle({LIB}.HandleKindList, -1), {ops})"
                )
            }
            GoTy::Map { key, value } => {
                let ops = self.build_map_ops_expr(key, value, owner);
                let wrap = if self.bridge3_optional_nillable(value).is_some() {
                    "WrapOptionalMapRef"
                } else {
                    "WrapMapRef"
                };
                format!(
                    "{LIB}.{wrap}({NATIVE}.Program, {r}.ReadSlotRefHandle({LIB}.HandleKindMap, -1), {ops})"
                )
            }
            GoTy::Tuple(key) => {
                let h = format!("{r}.ReadSlotRefHandle({LIB}.HandleKindTuple, -1)");
                self.build_tuple_wrap_expr(key, owner, &h)
            }
            GoTy::Future { value } => {
                let r_ty = self.bridge3_go_type(value, owner, true);
                let dec = self.decode_slot_expr(value, owner, "fr");
                format!(
                    "{LIB}.WrapFutureRef({NATIVE}.Program, {r}.ReadSlotRefHandle({LIB}.HandleKindFuture, -1), func(fr *{LIB}.Reader) {r_ty} {{ return {dec} }})"
                )
            }
            GoTy::Optional(inner) => {
                let ret_ty = self.bridge3_go_type(ty, owner, true);
                let inner_expr = self.decode_slot_expr(inner, owner, r);
                if self.bridge3_is_nillable(inner) {
                    format!(
                        "func() {ret_ty} {{ if {r}.PeekSlotTag() == int({LIB}.SlotNull) {{ {r}.U8(); return nil }}; return {inner_expr} }}()"
                    )
                } else {
                    format!(
                        "func() {ret_ty} {{ if {r}.PeekSlotTag() == int({LIB}.SlotNull) {{ {r}.U8(); return nil }}; x := {inner_expr}; return &x }}()"
                    )
                }
            }
            GoTy::TypedUnion(key) => {
                let pkg_prefix = self.qual_pkg_prefix(owner);
                let u_unq = self.unq_union_name(owner, key);
                format!("{pkg_prefix}BAMLDecode{u_unq}Slot({r})")
            }
            GoTy::Opaque(name, _) => {
                let slot = self.type_slot(name);
                let decoder = self.opaque_decoder(ty, owner, slot);
                format!("{decoder}({r})")
            }
            GoTy::Function(key) => {
                let helper = self.bridge3_returned_fn_helper(key, owner);
                format!("{helper}({r}.ReadSlotRefHandle({LIB}.HandleKindFunction, -1))")
            }
            _ => self
                .decode_value_slot_expr(ty, owner, "0")
                .replace("\u{1}r", r),
        }
    }

    /// Builds a Go expression of type `*bamllib.RealizedTy` representing `ty`.
    pub(crate) fn realized_ty_expr(&mut self, ty: &GoTy, owner: &BaseName, prog: &str) -> String {
        self.lib_import();
        match ty {
            GoTy::Int => format!("{LIB}.RTInt()"),
            GoTy::Bigint => format!("{LIB}.RTBigint()"),
            GoTy::Float => format!("{LIB}.RTFloat()"),
            GoTy::String => format!("{LIB}.RTString()"),
            GoTy::Bool => format!("{LIB}.RTBool()"),
            GoTy::Null => format!("{LIB}.RTNull()"),
            GoTy::Uint8Array => format!("{LIB}.RTUint8Array()"),
            GoTy::ReflectedType => format!("{LIB}.RTType()"),
            GoTy::Json => format!("{LIB}.RTJson()"),
            GoTy::Literal(GoLiteral::Int(i)) => format!("{LIB}.RTLiteralInt({i})"),
            GoTy::Literal(GoLiteral::Bool(b)) => format!("{LIB}.RTLiteralBool({b})"),
            GoTy::Literal(GoLiteral::String(s)) => format!("{LIB}.RTLiteralString({s:?})"),
            GoTy::Literal(GoLiteral::Float(f)) => format!("{LIB}.RTLiteralFloat({f:?})"),
            GoTy::Literal(GoLiteral::Bigint(n)) => {
                self.runtime_import();
                format!("{LIB}.RTLiteralBigint(baml_go.MustBigIntLiteral({n:?}))")
            }
            GoTy::Class(name, args) | GoTy::Opaque(name, args) => {
                let slot = self.type_slot(name);
                if args.is_empty() {
                    format!("{LIB}.RTClass({prog}.NominalHead({slot}))")
                } else {
                    let arg_exprs: Vec<String> = args
                        .iter()
                        .map(|a| self.realized_ty_expr(a, owner, prog))
                        .collect();
                    format!(
                        "{LIB}.RTClass({prog}.NominalHead({slot}), {})",
                        arg_exprs.join(", ")
                    )
                }
            }
            GoTy::Interface(name, args) => {
                let slot = self.type_slot(name);
                if args.is_empty() {
                    format!("{LIB}.RTInterface({prog}.NominalHead({slot}), nil, nil)")
                } else {
                    let arg_exprs: Vec<String> = args
                        .iter()
                        .map(|a| self.realized_ty_expr(a, owner, prog))
                        .collect();
                    format!(
                        "{LIB}.RTInterface({prog}.NominalHead({slot}), []*{LIB}.RealizedTy{{{}}}, nil)",
                        arg_exprs.join(", ")
                    )
                }
            }
            GoTy::Media(kind) => {
                let slot = self.type_slot(&Self::media_name(*kind));
                format!("{LIB}.RTClass({prog}.NominalHead({slot}))")
            }
            GoTy::Enum(name) => {
                let slot = self.type_slot(name);
                format!("{LIB}.RTEnum({prog}.NominalHead({slot}))")
            }
            GoTy::EnumVariant(name, variant) => {
                let slot = self.type_slot(name);
                let v = variant.as_str();
                format!("{LIB}.RTEnumVariant({prog}.NominalHead({slot}), {v:?})")
            }
            GoTy::List(inner) => {
                let elem = self.realized_ty_expr(inner, owner, prog);
                format!("{LIB}.RTList({elem})")
            }
            GoTy::Map { key, value } => {
                let k = self.realized_ty_expr(key, owner, prog);
                let v = self.realized_ty_expr(value, owner, prog);
                format!("{LIB}.RTMap({k}, {v})")
            }
            GoTy::Optional(inner) => {
                let i = self.realized_ty_expr(inner, owner, prog);
                format!("{LIB}.RTOptional({i})")
            }
            GoTy::Tuple(key) => {
                let elems: Vec<String> = key
                    .slots()
                    .iter()
                    .map(|s| self.realized_ty_expr(s, owner, prog))
                    .collect();
                format!("{LIB}.RTTuple({})", elems.join(", "))
            }
            GoTy::TypedUnion(key) => {
                let members: Vec<String> = key
                    .members()
                    .iter()
                    .map(|m| self.realized_ty_expr(m, owner, prog))
                    .collect();
                format!("{LIB}.RTUnion({})", members.join(", "))
            }
            GoTy::DynamicUnion { key, nullable } => {
                let members: Vec<String> = key
                    .members()
                    .iter()
                    .map(|m| self.realized_ty_expr(m, owner, prog))
                    .collect();
                if *nullable {
                    format!("{LIB}.RTOptional({LIB}.RTUnion({}))", members.join(", "))
                } else {
                    format!("{LIB}.RTUnion({})", members.join(", "))
                }
            }
            GoTy::Future { value } => {
                let v = self.realized_ty_expr(value, owner, prog);
                format!("{LIB}.RTFuture({v}, nil)")
            }
            GoTy::Function(key) => {
                let mut params = Vec::new();
                for p in key.params() {
                    let pty = self.realized_ty_expr(p.ty(), owner, prog);
                    let is_opt = p.mode() == crate::types::GoFunctionParamMode::Optional;
                    let mode = if is_opt {
                        format!("{LIB}.FunctionParamOptional")
                    } else {
                        format!("{LIB}.FunctionParamRequired")
                    };
                    if is_opt && let Some(name) = p.name() {
                        let s = name.as_str();
                        params.push(format!(
                            "func() {LIB}.FunctionParamTy {{ n := {s:?}; return {LIB}.FunctionParamTy{{Name: &n, Ty: {pty}, Mode: {mode}}} }}()"
                        ));
                        continue;
                    }
                    params.push(format!("{LIB}.FunctionParamTy{{Ty: {pty}, Mode: {mode}}}"));
                }
                let ret = match key.returns() {
                    GoCallbackReturn::Value(r) => self.realized_ty_expr(r, owner, prog),
                    GoCallbackReturn::Null => format!("{LIB}.RTNull()"),
                    GoCallbackReturn::Never => format!("{LIB}.RTNever()"),
                };
                let throws = match key.throws() {
                    crate::types::GoCallbackThrows::Never => format!("{LIB}.RTNever()"),
                    crate::types::GoCallbackThrows::Values {
                        thrown,
                        host_callable: false,
                    } => self.realized_ty_expr(thrown, owner, prog),
                    _ => "nil".to_string(),
                };
                format!(
                    "{LIB}.RTFunction([]{LIB}.FunctionParamTy{{{}}}, {ret}, {throws})",
                    params.join(", ")
                )
            }
            GoTy::RecursiveAlias(name) => {
                let qn = describe_name(name);
                format!("{LIB}.RTTypeAliasByName({qn:?})")
            }
            GoTy::HostValue => {
                format!("{LIB}.RTClass({prog}.ClassHeadByName(\"baml.host.Value\"))")
            }
            GoTy::TypeVar(_) => {
                let go = self.go_type(ty, owner);
                format!("{LIB}.MustRealizedTyOf[{go}]({prog})")
            }
            _ => format!("{LIB}.RTUnknown()"),
        }
    }

    /// Emits a Go expression wrapping an already-adopted `*bamllib.Handle` `h`
    /// into the Go surface type of handle arm `ty`.
    fn wrap_adopted_handle_expr(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        r: &str,
        h: &str,
    ) -> String {
        match ty {
            GoTy::Class(name, args)
                if args.is_empty() && self.bridge3_class_has_handle_ty(name) =>
            {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                format!("{pkg_prefix}BAMLWrap{cls_unq}({h})")
            }
            GoTy::Class(name, args) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let cls_unq = self
                    .qual_class(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let arg_tys: Vec<String> = args
                    .iter()
                    .map(|a| self.bridge3_go_type(a, owner, true))
                    .collect();
                format!("{pkg_prefix}BAMLWrap{cls_unq}[{}]({h})", arg_tys.join(", "))
            }
            GoTy::Interface(name, args) => {
                let pkg_prefix = self.qual_pkg_prefix(name.package());
                let iface_unq = self
                    .qual_interface(name)
                    .rsplit('.')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                if args.is_empty() {
                    format!("{pkg_prefix}BAMLWrap{iface_unq}({h})")
                } else {
                    let arg_tys: Vec<String> = args
                        .iter()
                        .map(|a| self.bridge3_go_type(a, owner, true))
                        .collect();
                    format!(
                        "{pkg_prefix}BAMLWrap{iface_unq}[{}]({h})",
                        arg_tys.join(", ")
                    )
                }
            }
            GoTy::List(inner) => {
                let ops = self.build_list_ops_expr(inner, owner);
                let wrap = if self.bridge3_optional_nillable(inner).is_some() {
                    "WrapOptionalListRef"
                } else {
                    "WrapListRef"
                };
                format!("{LIB}.{wrap}({NATIVE}.Program, {h}, {ops})")
            }
            GoTy::Map { key, value } => {
                let ops = self.build_map_ops_expr(key, value, owner);
                let wrap = if self.bridge3_optional_nillable(value).is_some() {
                    "WrapOptionalMapRef"
                } else {
                    "WrapMapRef"
                };
                format!("{LIB}.{wrap}({NATIVE}.Program, {h}, {ops})")
            }
            GoTy::Tuple(key) => self.build_tuple_wrap_expr(key, owner, h),
            GoTy::Future { value } => {
                let r_ty = self.bridge3_go_type(value, owner, true);
                let dec = self.decode_slot_expr(value, owner, "fr");
                format!(
                    "{LIB}.WrapFutureRef({NATIVE}.Program, {h}, func(fr *{LIB}.Reader) {r_ty} {{ return {dec} }})"
                )
            }
            GoTy::Function(key) => {
                let helper = self.bridge3_returned_fn_helper(key, owner);
                format!("{helper}({h})")
            }
            GoTy::Opaque(..) => {
                self.runtime_import();
                let go = self.go_type(ty, owner);
                format!(
                    "func() (v {go}) {{ x, err := v.BAMLDecode(baml_go.NativeOpaqueValue({h})); if err != nil {{ {r}.Fail(err); return v }}; v, _ = x.({go}); return v }}()"
                )
            }
            GoTy::Media(kind) => {
                self.runtime_import();
                let slot = self.type_slot(&Self::media_name(*kind));
                let go_name = crate::media_go_type(*kind);
                format!(
                    "func() baml_go.{go_name} {{ url, rawBytes, b64, mimeType, fileName := {r}.ReadMediaHandle({NATIVE}.Program, {slot}, {h}); return baml_go.New{go_name}FromNativeFields(url, rawBytes, b64, mimeType, fileName) }}()"
                )
            }
            _ => h.to_string(),
        }
    }

    /// Emits a deterministic single-switch `BAMLDecode<Union>Slot(r)` (plus
    /// `BAMLWrap<Union>Handle` when the union contains handle arms).
    ///
    /// Zero `Mark`/`Reset` loops for inline scalars/literals/enums, and zero
    /// speculative adoption for handles: `SlotRefHandle` peeks `(hid, hk, rtid)`,
    /// resolves `actual *RealizedTy` ONCE, matches deterministically against
    /// arms (specific before catch-all), and advances & adopts `hid` ONCE.
    #[allow(clippy::too_many_lines)]
    fn render_bridge3_union_decoder(
        &mut self,
        owner: &BaseName,
        union_go: &str,
        unq_union: &str,
        arm_infos: &[(GoTy, String, String)],
    ) -> (String, bool, String, Option<String>) {
        type EnumArmGroup = (Vec<(BaseName, String)>, Option<String>);

        let mut null_arm: Option<String> = None;
        let mut bool_lits: Vec<(bool, String)> = Vec::new();
        let mut bool_arm: Option<String> = None;
        let mut int_lits: Vec<(i64, String)> = Vec::new();
        let mut int_arm: Option<String> = None;
        let mut float_lits: Vec<(String, String)> = Vec::new();
        let mut float_arm: Option<String> = None;
        let mut string_lits: Vec<(String, String)> = Vec::new();
        let mut string_arm: Option<String> = None;
        let mut bytes_arm: Option<String> = None;
        let mut bigint_lits: Vec<(String, String)> = Vec::new();
        let mut bigint_arm: Option<String> = None;
        let mut enum_groups: BTreeMap<Name, EnumArmGroup> = BTreeMap::new();
        let mut host_value_arm: Option<String> = None;
        let mut reflected_type_arm: Option<String> = None;
        let mut local_class_arms: Vec<Name> = Vec::new();
        let mut xpkg_class_arms: Vec<(Name, String)> = Vec::new();
        let mut other_handle_arms: Vec<(GoTy, String)> = Vec::new();
        let mut interface_arms: Vec<(Name, Box<[GoTy]>, Option<String>)> = Vec::new();
        let mut rec_alias_arms: Vec<(Name, String)> = Vec::new();
        let mut json_arm: Option<String> = None;
        let mut dyn_union_arms: Vec<(GoTy, String)> = Vec::new();

        for (member, wrapper, _) in arm_infos {
            match member {
                GoTy::Null => null_arm = Some(wrapper.clone()),
                GoTy::Bool => bool_arm = Some(wrapper.clone()),
                GoTy::Literal(GoLiteral::Bool(b)) => bool_lits.push((*b, wrapper.clone())),
                GoTy::Int => int_arm = Some(wrapper.clone()),
                GoTy::Literal(GoLiteral::Int(i)) => int_lits.push((*i, wrapper.clone())),
                GoTy::Float => float_arm = Some(wrapper.clone()),
                GoTy::Literal(GoLiteral::Float(f)) => float_lits.push((f.clone(), wrapper.clone())),
                GoTy::String => string_arm = Some(wrapper.clone()),
                GoTy::Literal(GoLiteral::String(s)) => {
                    string_lits.push((s.clone(), wrapper.clone()));
                }
                GoTy::Uint8Array => bytes_arm = Some(wrapper.clone()),
                GoTy::Bigint => bigint_arm = Some(wrapper.clone()),
                GoTy::Literal(GoLiteral::Bigint(n)) => {
                    bigint_lits.push((n.clone(), wrapper.clone()));
                }
                GoTy::Enum(name) => {
                    enum_groups.entry(name.clone()).or_default().1 = Some(wrapper.clone());
                }
                GoTy::EnumVariant(name, variant) => {
                    enum_groups
                        .entry(name.clone())
                        .or_default()
                        .0
                        .push((variant.clone(), wrapper.clone()));
                }
                GoTy::HostValue => host_value_arm = Some(wrapper.clone()),
                GoTy::ReflectedType => reflected_type_arm = Some(wrapper.clone()),
                GoTy::Class(name, args)
                    if args.is_empty() && self.bridge3_class_has_handle_ty(name) =>
                {
                    if name.package() == owner {
                        local_class_arms.push(name.clone());
                    } else {
                        xpkg_class_arms.push((name.clone(), wrapper.clone()));
                    }
                }
                GoTy::Interface(name, args) if self.bridge3_interface_has_handle_ty(name) => {
                    if args.is_empty() && name.package() == owner {
                        interface_arms.push((name.clone(), args.clone(), None));
                    } else {
                        interface_arms.push((name.clone(), args.clone(), Some(wrapper.clone())));
                    }
                }
                GoTy::Class(..)
                | GoTy::Opaque(..)
                | GoTy::Media(_)
                | GoTy::List(_)
                | GoTy::Map { .. }
                | GoTy::Tuple(_)
                | GoTy::Future { .. }
                | GoTy::Function(_) => {
                    other_handle_arms.push((member.clone(), wrapper.clone()));
                }
                GoTy::RecursiveAlias(name) => rec_alias_arms.push((name.clone(), wrapper.clone())),
                GoTy::Json => json_arm = Some(wrapper.clone()),
                GoTy::DynamicUnion { .. } => {
                    dyn_union_arms.push((member.clone(), wrapper.clone()));
                }
                _ => {
                    other_handle_arms.push((member.clone(), wrapper.clone()));
                }
            }
        }

        let catchall_leaf_wrapper = json_arm
            .as_ref()
            .or_else(|| dyn_union_arms.first().map(|(_, w)| w))
            .cloned();

        let mut cases = String::new();

        // SlotNull
        if let Some(w) = null_arm.as_ref() {
            self.runtime_import();
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotNull):\n\t\tr.U8()\n\t\treturn {w}{{Value: baml_go.Null{{}}}}"
            );
        } else if let Some(w) = catchall_leaf_wrapper.as_ref() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotNull):\n\t\tr.U8()\n\t\treturn {w}{{Value: nil}}"
            );
        }

        // SlotBool
        if !bool_lits.is_empty() || bool_arm.is_some() || catchall_leaf_wrapper.is_some() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotBool):\n\t\tv := r.ReadSlotBool()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}"
            );
            for (b, w) in &bool_lits {
                let _ = writeln!(
                    cases,
                    "\t\tif v == {b} {{\n\t\t\treturn {w}{{Value: v}}\n\t\t}}"
                );
            }
            if let Some(w) = bool_arm.as_ref().or(catchall_leaf_wrapper.as_ref()) {
                let _ = writeln!(cases, "\t\treturn {w}{{Value: v}}");
            }
        }

        // SlotInt
        if !int_lits.is_empty() || int_arm.is_some() || catchall_leaf_wrapper.is_some() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotInt):\n\t\tv := r.ReadSlotInt()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}"
            );
            if !int_lits.is_empty() {
                let _ = writeln!(cases, "\t\tswitch v {{");
                for (i, w) in &int_lits {
                    let _ = writeln!(cases, "\t\tcase {i}:\n\t\t\treturn {w}{{Value: v}}");
                }
                let _ = writeln!(cases, "\t\t}}");
            }
            if let Some(w) = int_arm.as_ref().or(catchall_leaf_wrapper.as_ref()) {
                let _ = writeln!(cases, "\t\treturn {w}{{Value: v}}");
            }
        }

        // SlotFloat
        if !float_lits.is_empty() || float_arm.is_some() || catchall_leaf_wrapper.is_some() {
            if !float_lits.is_empty() {
                self.runtime_import();
            }
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotFloat):\n\t\tv := r.ReadSlotFloat()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}"
            );
            for (f, w) in &float_lits {
                let _ = writeln!(
                    cases,
                    "\t\tif v == baml_go.MustFloatLiteral({f:?}) {{\n\t\t\treturn {w}{{Value: v}}\n\t\t}}"
                );
            }
            if let Some(w) = float_arm.as_ref().or(catchall_leaf_wrapper.as_ref()) {
                let _ = writeln!(cases, "\t\treturn {w}{{Value: v}}");
            }
        }

        // SlotString
        if !string_lits.is_empty() || string_arm.is_some() || catchall_leaf_wrapper.is_some() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotString):\n\t\tv := r.ReadSlotString()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}"
            );
            if !string_lits.is_empty() {
                let _ = writeln!(cases, "\t\tswitch v {{");
                for (s, w) in &string_lits {
                    let _ = writeln!(cases, "\t\tcase {s:?}:\n\t\t\treturn {w}{{Value: v}}");
                }
                let _ = writeln!(cases, "\t\t}}");
            }
            if let Some(w) = string_arm.as_ref().or(catchall_leaf_wrapper.as_ref()) {
                let _ = writeln!(cases, "\t\treturn {w}{{Value: v}}");
            }
        }

        // SlotBytes
        if let Some(w) = bytes_arm
            .as_ref()
            .or_else(|| dyn_union_arms.first().map(|(_, w)| w))
        {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotBytes):\n\t\tv := r.ReadSlotBytes()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}\n\t\treturn {w}{{Value: v}}"
            );
        }

        // SlotBigInt
        if !bigint_lits.is_empty() || bigint_arm.is_some() || catchall_leaf_wrapper.is_some() {
            if !bigint_lits.is_empty() {
                self.runtime_import();
            }
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotBigInt):\n\t\tv := r.ReadSlotBigInt()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}"
            );
            for (n, w) in &bigint_lits {
                let _ = writeln!(
                    cases,
                    "\t\tif v != nil && v.Cmp(baml_go.MustBigIntLiteral({n:?})) == 0 {{\n\t\t\treturn {w}{{Value: v}}\n\t\t}}"
                );
            }
            if let Some(w) = bigint_arm.as_ref().or(catchall_leaf_wrapper.as_ref()) {
                let _ = writeln!(cases, "\t\treturn {w}{{Value: v}}");
            }
        }

        // SlotEnum
        if !enum_groups.is_empty() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotEnum):\n\t\tr.U8()\n\t\ttid := r.U32()\n\t\tvidx := r.U32()\n\t\tif r.Err() != nil {{\n\t\t\treturn nil\n\t\t}}\n\t\tswitch tid {{"
            );
            for (name, (ev_arms, whole_arm)) in &enum_groups {
                let slot = self.type_slot(name);
                // Ensure the enum's Go package is imported and its codec registered.
                let _ = self.go_type(&GoTy::Enum(name.clone()), owner);
                let Symbol::Enum(enum_) = &self.pool[name] else {
                    continue;
                };
                let variants: Vec<BaseName> =
                    enum_.variants.iter().map(|v| v.name.clone()).collect();
                let _ = writeln!(
                    cases,
                    "\t\tcase {NATIVE}.Program.TypeID({slot}):\n\t\t\tswitch vidx {{"
                );
                for (idx, vname) in variants.iter().enumerate() {
                    if let Some((_, w)) = ev_arms.iter().find(|(v, _)| v == vname) {
                        let ident = self.variant_ident(name, vname);
                        let _ = writeln!(
                            cases,
                            "\t\t\tcase {idx}:\n\t\t\t\treturn {w}{{Value: {ident}}}"
                        );
                    } else if let Some(w) = whole_arm.as_ref() {
                        let ident = self.variant_ident(name, vname);
                        let _ = writeln!(
                            cases,
                            "\t\t\tcase {idx}:\n\t\t\t\treturn {w}{{Value: {ident}}}"
                        );
                    }
                }
                let _ = writeln!(cases, "\t\t\t}}");
            }
            let _ = writeln!(cases, "\t\t}}");
        } else if let Some((_, w)) = dyn_union_arms.first() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotEnum):\n\t\treturn {w}{{Value: r.ReadSlotAny(0)}}"
            );
        }

        // SlotHostValue
        if let Some(w) = host_value_arm.as_ref() {
            let dec = self.decode_slot_expr(&GoTy::HostValue, owner, "r");
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotHostValue):\n\t\treturn {w}{{Value: {dec}}}"
            );
        }

        // SlotType
        if let Some(w) = reflected_type_arm.as_ref() {
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotType):\n\t\treturn {w}{{Value: r.SDReflectedType()}}"
            );
        }

        // SlotRefHandle
        let has_non_generic_classes = !local_class_arms.is_empty() || !xpkg_class_arms.is_empty();
        let has_interface_arms = !interface_arms.is_empty();
        let needs_resolved_actual = !other_handle_arms.is_empty()
            || !rec_alias_arms.is_empty()
            || json_arm.is_some()
            || !dyn_union_arms.is_empty();
        let has_handle_arms =
            has_non_generic_classes || has_interface_arms || needs_resolved_actual;

        let mut wrap_handle_checks = String::new();
        let mut match_handle_clauses: Vec<String> = Vec::new();
        let mut match_handle_id_clauses: Vec<String> = Vec::new();

        if has_handle_arms {
            let uses_hk =
                has_non_generic_classes || json_arm.is_some() || !dyn_union_arms.is_empty();
            let hk_bind = if uses_hk { "hk" } else { "_" };
            let _ = writeln!(
                cases,
                "\tcase int({LIB}.SlotRefHandle):\n\t\thid, {hk_bind}, rtid, ok := r.PeekSlotRefHandle()\n\t\tif !ok {{\n\t\t\tr.Failf(\"invalid SlotRefHandle for {union_go}\")\n\t\t\treturn nil\n\t\t}}"
            );

            if has_non_generic_classes {
                let _ = writeln!(
                    cases,
                    "\t\tif hk == {LIB}.HandleKindInstance {{\n\t\t\tswitch rtid {{"
                );
                for name in &local_class_arms {
                    let slot = self.type_slot(name);
                    let cls_go = self.qual_class(name);
                    let _ = writeln!(
                        cases,
                        "\t\t\tcase {NATIVE}.Program.TypeID({slot}):\n\t\t\t\tr.P += 14\n\t\t\t\th := r.AdoptHandle(hid)\n\t\t\t\tif r.Err() != nil || h == nil {{\n\t\t\t\t\treturn nil\n\t\t\t\t}}\n\t\t\t\treturn BAMLWrap{cls_go}(h)"
                    );
                    let exp = format!("{LIB}.RTClass(p.NominalHead({slot}))");
                    match_handle_clauses.push(format!("actual.MatchesExpected({exp})"));
                    let exp_w = format!("{LIB}.RTClass({NATIVE}.Program.NominalHead({slot}))");
                    let _ = writeln!(
                        wrap_handle_checks,
                        "\tif actual.MatchesExpected({exp_w}) {{\n\t\treturn BAMLWrap{cls_go}(h), nil\n\t}}"
                    );
                }
                for (name, w) in &xpkg_class_arms {
                    let slot = self.type_slot(name);
                    let pkg_prefix = self.qual_pkg_prefix(name.package());
                    let cls_unq = self
                        .qual_class(name)
                        .rsplit('.')
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    let _ = writeln!(
                        cases,
                        "\t\t\tcase {NATIVE}.Program.TypeID({slot}):\n\t\t\t\tr.P += 14\n\t\t\t\th := r.AdoptHandle(hid)\n\t\t\t\tif r.Err() != nil || h == nil {{\n\t\t\t\t\treturn nil\n\t\t\t\t}}\n\t\t\t\treturn {w}{{Value: {pkg_prefix}BAMLWrap{cls_unq}(h)}}"
                    );
                    let exp = format!("{LIB}.RTClass(p.NominalHead({slot}))");
                    match_handle_clauses.push(format!("actual.MatchesExpected({exp})"));
                    let exp_w = format!("{LIB}.RTClass({NATIVE}.Program.NominalHead({slot}))");
                    let _ = writeln!(
                        wrap_handle_checks,
                        "\tif actual.MatchesExpected({exp_w}) {{\n\t\treturn {w}{{Value: {pkg_prefix}BAMLWrap{cls_unq}(h)}}, nil\n\t}}"
                    );
                }
                let _ = writeln!(cases, "\t\t\t}}\n\t\t}}");
            }

            if needs_resolved_actual {
                let _ = writeln!(
                    cases,
                    "\t\tactual, rok := r.ResolveHandleType(hid, rtid)\n\t\tif !rok {{\n\t\t\tr.Failf(\"failed to resolve runtime type for handle in {union_go}\")\n\t\t\treturn nil\n\t\t}}"
                );

                for (member, w) in &other_handle_arms {
                    let expected_prog =
                        self.realized_ty_expr(member, owner, &format!("{NATIVE}.Program"));
                    let expected_p = self.realized_ty_expr(member, owner, "p");
                    let wrap_expr = self.wrap_adopted_handle_expr(member, owner, "r", "h");
                    let _ = writeln!(
                        cases,
                        "\t\tif actual.MatchesExpected({expected_prog}) {{\n\t\t\tr.P += 14\n\t\t\th := r.AdoptHandle(hid)\n\t\t\tif r.Err() != nil || h == nil {{\n\t\t\t\treturn nil\n\t\t\t}}\n\t\t\th.SetRealizedType(actual)\n\t\t\treturn {w}{{Value: {wrap_expr}}}\n\t\t}}"
                    );
                    match_handle_clauses.push(format!("actual.MatchesExpected({expected_p})"));
                    let _ = writeln!(
                        wrap_handle_checks,
                        "\tif actual.MatchesExpected({expected_prog}) {{\n\t\treturn {w}{{Value: {wrap_expr}}}, nil\n\t}}"
                    );
                }

                for (aname, w) in &rec_alias_arms {
                    let expected_prog = self.realized_ty_expr(
                        &GoTy::RecursiveAlias(aname.clone()),
                        owner,
                        &format!("{NATIVE}.Program"),
                    );
                    let expected_p =
                        self.realized_ty_expr(&GoTy::RecursiveAlias(aname.clone()), owner, "p");
                    let (_, decoder) = self.alias_codec(aname);
                    let _ = writeln!(
                        cases,
                        "\t\tif actual.MatchesExpected({expected_prog}) {{\n\t\t\treturn {w}{{Value: {decoder}(r, 0)}}\n\t\t}}"
                    );
                    match_handle_clauses.push(format!("actual.MatchesExpected({expected_p})"));
                }

                if let Some(w) = json_arm.as_ref() {
                    let _ = writeln!(
                        cases,
                        "\t\tif actual.InhabitsJson() && (hk == {LIB}.HandleKindList || hk == {LIB}.HandleKindMap) {{\n\t\t\tr.P += 14\n\t\t\treturn {w}{{Value: r.ReadRawHandleAsJSON(hid, hk, 0)}}\n\t\t}}"
                    );
                    match_handle_clauses.push("actual.InhabitsJson()".to_string());
                    let _ = writeln!(
                        wrap_handle_checks,
                        "\tif actual.InhabitsJson() {{\n\t\thk := uint8({LIB}.HandleKindMap)\n\t\tif actual.Kind == {LIB}.RealizedTyList {{\n\t\t\thk = {LIB}.HandleKindList\n\t\t}}\n\t\treturn {w}{{Value: r.ReadHandleAsJSON(h, hk, 0)}}, nil\n\t}}"
                    );
                }
            }

            if has_interface_arms {
                for (iname, iargs, wrapper_opt) in &interface_arms {
                    let islot = self.type_slot(iname);
                    let mut targ_exprs = String::new();
                    for a in iargs {
                        let a_go = self.bridge3_go_type(a, owner, true);
                        let _ = write!(targ_exprs, ", {LIB}.TypeArgOf[{a_go}]");
                    }
                    let iface_ty = GoTy::Interface(iname.clone(), iargs.clone());
                    let wrap_expr = self.wrap_adopted_handle_expr(&iface_ty, owner, "r", "h");
                    let ret_val = match wrapper_opt {
                        Some(w) => format!("{w}{{Value: {wrap_expr}}}"),
                        None => wrap_expr,
                    };
                    let _ = writeln!(
                        cases,
                        "\t\tif tj, err := {LIB}.InterfaceTypeJSON({NATIVE}.Program, {islot}{targ_exprs}); err == nil && r.MatchHandleIsType(hid, rtid, tj) {{\n\
                         \t\t\tr.P += 14\n\
                         \t\t\th := r.AdoptHandle(hid)\n\
                         \t\t\tif r.Err() != nil || h == nil {{\n\
                         \t\t\t\treturn nil\n\
                         \t\t\t}}\n\
                         \t\t\treturn {ret_val}\n\
                         \t\t}}"
                    );
                    match_handle_id_clauses.push(format!(
                        "func() bool {{ tj, err := {LIB}.InterfaceTypeJSON(p, {islot}{targ_exprs}); if err != nil {{ return false }}; ok, err := p.HandleIsType(hid, rtid, tj); return err == nil && ok }}()"
                    ));
                    let _ = writeln!(
                        wrap_handle_checks,
                        "\tif h != nil {{\n\
                         \t\tif tj, err := {LIB}.InterfaceTypeJSON({NATIVE}.Program, {islot}{targ_exprs}); err == nil {{\n\
                         \t\t\tif ok, err := {NATIVE}.Program.HandleIsType(h.ID(), ^uint32(0), tj); err == nil && ok {{\n\
                         \t\t\t\treturn {ret_val}, nil\n\
                         \t\t\t}}\n\
                         \t\t}}\n\
                         \t}}"
                    );
                }
            }

            if let Some((_, w)) = dyn_union_arms.first() {
                let _ = writeln!(
                    cases,
                    "\t\tr.P += 14\n\t\th := r.AdoptHandle(hid)\n\t\tif r.Err() != nil || h == nil {{\n\t\t\treturn nil\n\t\t}}\n\t\treturn {w}{{Value: r.WrapDynamicHandle(h, hk, rtid, actual)}}"
                );
                match_handle_clauses.push("true".to_string());
                let _ = writeln!(
                    wrap_handle_checks,
                    "\treturn {w}{{Value: r.WrapDynamicHandle(h, 0xFF, ^uint32(0), actual)}}, nil"
                );
            } else if needs_resolved_actual {
                let _ = writeln!(
                    cases,
                    "\t\tr.Failf(\"handle of type %s did not match any arm of {union_go}\", actual)\n\t\treturn nil"
                );
            } else {
                let _ = writeln!(
                    cases,
                    "\t\tr.Failf(\"handle did not match any arm of {union_go}\")\n\t\treturn nil"
                );
            }
        }

        // If a recursive alias arm can also inhabit non-handle slots, decode via its alias decoder in default.
        let mut default_body = String::new();
        for (aname, w) in &rec_alias_arms {
            let (_, decoder) = self.alias_codec(aname);
            let _ = writeln!(
                default_body,
                "\t\t{{\n\t\t\tmark := r.Mark()\n\t\t\tv := {decoder}(r, 0)\n\t\t\tif r.Err() == nil {{\n\t\t\t\treturn {w}{{Value: v}}\n\t\t\t}}\n\t\t\tr.Reset(mark)\n\t\t}}"
            );
        }

        let mut fn_out = String::new();
        let _ = writeln!(
            fn_out,
            "func BAMLDecode{unq_union}Slot(r *{LIB}.Reader) {union_go} {{\n\
             \tswitch r.PeekSlotTag() {{\n\
             {cases}\tdefault:\n\
             {default_body}\t}}\n\
             \tr.Failf(\"value did not match any arm of {union_go}\")\n\
             \treturn nil\n\
             }}\n"
        );

        let emit_wrap_handle = has_handle_arms && !wrap_handle_checks.is_empty();
        if emit_wrap_handle {
            let needs_r = wrap_handle_checks.contains("r.");
            let r_param = if needs_r { "r" } else { "_" };
            let tail = if dyn_union_arms.is_empty() {
                format!("\treturn nil, {LIB}.UnexpectedRefType({union_go:?}, actual)\n")
            } else {
                String::new()
            };
            let _ = writeln!(
                fn_out,
                "func BAMLWrap{unq_union}Handle({r_param} *{LIB}.Reader, h *{LIB}.Handle, actual *{LIB}.RealizedTy) ({union_go}, error) {{\n\
                 {wrap_handle_checks}{tail}}}\n"
            );
        }

        let match_expr = if match_handle_clauses.is_empty() {
            "false".to_string()
        } else {
            match_handle_clauses.join(" || ")
        };

        let match_id_expr = if has_interface_arms {
            let mut all_clauses = match_handle_clauses;
            all_clauses.extend(match_handle_id_clauses);
            Some(all_clauses.join(" || "))
        } else {
            None
        };

        (fn_out, emit_wrap_handle, match_expr, match_id_expr)
    }

    pub(crate) fn build_list_ops_expr(&mut self, inner: &GoTy, owner: &BaseName) -> String {
        let elem_ty = self.bridge3_go_type(inner, owner, true);
        let dec_elem = self.decode_slot_expr(inner, owner, "lr");
        let enc_elem = self.encode_bridge3_slot(inner, owner, "lv", "lw", 2, true);
        format!(
            "{LIB}.ListOps[{elem_ty}]{{\n\
             \tDecodeElem: func(lr *{LIB}.Reader) {elem_ty} {{ return {dec_elem} }},\n\
             \tEncodeElem: func(lw *{LIB}.Writer, lv {elem_ty}) {{\n{enc_elem}\t}},\n\
             }}"
        )
    }

    pub(crate) fn build_map_ops_expr(
        &mut self,
        key: &GoTy,
        value: &GoTy,
        owner: &BaseName,
    ) -> String {
        let k_ty = self.bridge3_go_type(key, owner, false);
        let v_ty = self.bridge3_go_type(value, owner, true);
        let enc_k = self.encode_map_key_slot(key, "mk", "kw");
        let dec_k = self.decode_map_key_slot(key, "kr");
        let dec_v = self.decode_slot_expr(value, owner, "mr");
        let enc_v = self.encode_bridge3_slot(value, owner, "mv", "mw", 2, true);
        format!(
            "{LIB}.MapOps[{k_ty}, {v_ty}]{{\n\
             \tEncodeKey: func(kw *{LIB}.Writer, mk {k_ty}) {{ {enc_k} }},\n\
             \tDecodeKey: func(kr *{LIB}.Reader) {k_ty} {{ return {dec_k} }},\n\
             \tDecodeVal: func(mr *{LIB}.Reader) {v_ty} {{ return {dec_v} }},\n\
             \tEncodeVal: func(mw *{LIB}.Writer, mv {v_ty}) {{\n{enc_v}\t}},\n\
             }}"
        )
    }

    pub(crate) fn build_tuple_wrap_expr(
        &mut self,
        key: &crate::types::GoTupleKey,
        owner: &BaseName,
        handle_expr: &str,
    ) -> String {
        let slots = key.slots();
        if slots.len() == 2 {
            let t0 = self.bridge3_go_type(&slots[0], owner, true);
            let t1 = self.bridge3_go_type(&slots[1], owner, true);
            let d0 = self.decode_slot_expr(&slots[0], owner, "tr");
            let d1 = self.decode_slot_expr(&slots[1], owner, "tr");
            format!(
                "{LIB}.WrapTuple2Ref({NATIVE}.Program, {handle_expr}, \
                 func(tr *{LIB}.Reader) {t0} {{ return {d0} }}, \
                 func(tr *{LIB}.Reader) {t1} {{ return {d1} }})"
            )
        } else {
            let mut decs = Vec::new();
            for s in slots {
                let d = self.decode_slot_expr(s, owner, "tr");
                decs.push(format!("func(tr *{LIB}.Reader) any {{ return {d} }}"));
            }
            format!(
                "{LIB}.WrapTupleRef({NATIVE}.Program, {handle_expr}, []func(*{LIB}.Reader) any{{{}}})",
                decs.join(", "),
            )
        }
    }

    // ------------------------------------------------------------ S7 callbacks & S8 closures

    fn bridge3_adapt_returned_fn_to_callback(
        &mut self,
        key: &GoFunctionKey,
        owner: &BaseName,
        raw: &str,
    ) -> String {
        let cb_ty = self.bridge3_callback_go_type(key, owner);
        let mut sig_params = vec!["cbCtx context.Context".to_string()];
        let mut call_args = vec!["cbCtx".to_string()];
        for (i, p) in key.required_params().enumerate() {
            let p_go = self.bridge3_go_type(p.ty(), owner, true);
            sig_params.push(format!("p{i} {p_go}"));
            call_args.push(format!("p{i}"));
        }
        let call = format!("{raw}({})", call_args.join(", "));
        let body = match (key.ret().is_some(), key.throws().returns_error()) {
            (_, true) => format!("return {call}"),
            (true, false) => {
                format!("res, err := {call}; if err != nil {{ panic(err) }}; return res")
            }
            (false, false) => format!("if err := {call}; err != nil {{ panic(err) }}"),
        };
        let ret_sig = match (key.ret(), key.throws().returns_error()) {
            (Some(ret), true) => format!(" ({}, error)", self.bridge3_go_type(ret, owner, false)),
            (Some(ret), false) => format!(" {}", self.bridge3_go_type(ret, owner, false)),
            (None, true) => " error".to_string(),
            (None, false) => String::new(),
        };
        format!(
            "func() {cb_ty} {{ if {raw} == nil {{ return nil }}; return func({}){ret_sig} {{ {body} }} }}()",
            sig_params.join(", ")
        )
    }

    fn bridge3_host_fn_factory(
        &mut self,
        key: &GoFunctionKey,
        owner: &BaseName,
        returned_fn: bool,
    ) -> String {
        let name = self.helper_name("bridge3HostFn");
        let cb_ty = if returned_fn {
            self.bridge3_returned_fn_go_type(key, owner)
        } else {
            self.bridge3_callback_go_type(key, owner)
        };
        let n_params = key.required_params().count();

        let mut read_args = String::new();
        let mut call_args = vec!["ctx".to_string()];
        for (i, p) in key.required_params().enumerate() {
            let pty = p.ty().clone();
            let dec = self.decode_slot_expr(&pty, owner, "args");
            if returned_fn {
                match &pty {
                    GoTy::Function(inner_key) => {
                        let _ = writeln!(read_args, "\t\ta{i}Raw := {dec}");
                        let adapted = self.bridge3_adapt_returned_fn_to_callback(
                            inner_key,
                            owner,
                            &format!("a{i}Raw"),
                        );
                        let _ = writeln!(read_args, "\t\ta{i} := {adapted}");
                    }
                    GoTy::Optional(inner) if matches!(inner.as_ref(), GoTy::Function(_)) => {
                        let GoTy::Function(inner_key) = inner.as_ref() else {
                            unreachable!()
                        };
                        let _ = writeln!(read_args, "\t\ta{i}Raw := {dec}");
                        let adapted = self.bridge3_adapt_returned_fn_to_callback(
                            inner_key,
                            owner,
                            &format!("a{i}Raw"),
                        );
                        let _ = writeln!(read_args, "\t\ta{i} := {adapted}");
                    }
                    _ => {
                        let _ = writeln!(read_args, "\t\ta{i} := {dec}");
                    }
                }
            } else {
                let _ = writeln!(read_args, "\t\ta{i} := {dec}");
            }
            call_args.push(format!("a{i}"));
        }

        let mut body = format!(
            "func {name}(fn {cb_ty}) {LIB}.HostFn {{\n\
             \tif fn == nil {{\n\
             \t\treturn nil\n\
             \t}}\n\
             \treturn func(ctx context.Context, args *{LIB}.Reader, w *{LIB}.Writer) uint32 {{\n\
             \t\tif !args.Count({n_params}) {{\n\
             \t\t\treturn w.ArgumentError({NATIVE}.Program, args.Err())\n\
             \t\t}}\n\
             {read_args}\t\tif err := args.Done(); err != nil {{\n\
             \t\t\treturn w.ArgumentError({NATIVE}.Program, err)\n\
             \t\t}}\n"
        );

        let throws_err = key.throws().returns_error();
        let returns_err = returned_fn || throws_err;
        let mut handle_err = String::new();
        if returns_err {
            if throws_err && let Some(thrown) = key.throws().thrown() {
                let thrown_go = self.bridge3_go_type(thrown, owner, false);
                let enc_val = self.encode_bridge3_slot(thrown, owner, "t.Value", "w", 4, false);
                let _ = write!(
                    handle_err,
                    "\t\t\tif t, ok := err.(*baml_go.ThrownValue[{thrown_go}]); ok {{\n\
                     {enc_val}\
                     \t\t\t\tif werr := w.Err(); werr != nil {{\n\
                     \t\t\t\t\treturn w.ContractViolation({NATIVE}.Program, \"the callable's thrown value does not inhabit its declared type: \"+werr.Error())\n\
                     \t\t\t\t}}\n\
                     \t\t\t\treturn {LIB}.ReplyThrew\n\
                     \t\t\t}}\n"
                );
            }
            let _ = writeln!(handle_err, "\t\t\treturn w.Failure({NATIVE}.Program, err)");
        }
        match (key.returns(), returns_err) {
            (GoCallbackReturn::Null, false) => {
                let _ = writeln!(
                    body,
                    "\t\tfn({})\n\t\tw.WriteSlotNull()\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Null, true) => {
                let _ = writeln!(
                    body,
                    "\t\tif err := fn({}); err != nil {{\n{handle_err}\t\t}}\n\t\tw.WriteSlotNull()\n\t\treturn {LIB}.ReplyReturned",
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
                    "\t\tif err := fn({}); err != nil {{\n{handle_err}\t\t}}\n\t\treturn w.ContractViolation({NATIVE}.Program, \"callback declared to return never returned\")",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Value(ret), false) => {
                let ret = ret.as_ref().clone();
                let enc = self.encode_bridge3_slot(&ret, owner, "res", "w", 2, false);
                let _ = writeln!(
                    body,
                    "\t\tres := fn({})\n{enc}\t\tif w.Err() != nil {{\n\t\t\treturn w.ResultError({NATIVE}.Program, w.Err())\n\t\t}}\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
            (GoCallbackReturn::Value(ret), true) => {
                let ret = ret.as_ref().clone();
                let enc = self.encode_bridge3_slot(&ret, owner, "res", "w", 2, returned_fn);
                let _ = writeln!(
                    body,
                    "\t\tres, err := fn({})\n\t\tif err != nil {{\n{handle_err}\t\t}}\n{enc}\t\tif w.Err() != nil {{\n\t\t\treturn w.ResultError({NATIVE}.Program, w.Err())\n\t\t}}\n\t\treturn {LIB}.ReplyReturned",
                    call_args.join(", ")
                );
            }
        }
        body.push_str("\t}\n}\n\n");
        self.helpers.push_str(&body);
        name
    }

    fn bridge3_returned_fn_helper(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        let name = self.helper_name("bridge3Closure");
        let fn_ty = self.bridge3_returned_fn_go_type(key, owner);
        let n_params = key.required_params().count();

        let mut sig_params = vec!["ctx context.Context".to_string()];
        let mut enc_args = String::new();
        for (i, p) in key.required_params().enumerate() {
            let pty = p.ty().clone();
            let in_ty = self.bridge3_go_type(&pty, owner, false);
            sig_params.push(format!("a{i} {in_ty}"));
            enc_args.push_str(&self.encode_bridge3_slot(
                &pty,
                owner,
                &format!("a{i}"),
                "w",
                2,
                false,
            ));
        }
        sig_params.push("options ...baml_go.CallOption".to_string());

        let ret_ty = key.ret().map(|r| self.bridge3_go_type(r, owner, true));
        let (ret_sig, zero_decl, fail_ret, ok_tail) = match (key.ret(), &ret_ty) {
            (Some(ret), Some(rty)) => {
                let dec = self.decode_slot_expr(ret, owner, "rd");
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
                "\t\trd.ReadSlotNull()\n\t\treturn call.End()".to_string(),
            ),
        };

        let body = format!(
            "func {name}(h *{LIB}.Handle) {fn_ty} {{\n\
             \treturn func({}) {ret_sig} {{\n\
             {zero_decl}\t\t_, timeout, cancel, err := baml_go.NativeCallOptions(\"closure\", options)\n\
             \t\tif err != nil {{\n\
             \t\t\t{fail_ret}\n\
             \t\t}}\n\
             \t\tcall, err := {NATIVE}.Program.BeginValue(ctx, h, timeout, cancel...)\n\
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

fn rename_ty_vars_simple(ty: &Ty, rename: &std::collections::HashMap<BaseName, BaseName>) -> Ty {
    if rename.is_empty() {
        return ty.clone();
    }
    match ty {
        Ty::TypeVar(param) => match rename.get(param.name()) {
            Some(new_name) => Ty::TypeVar(baml_type::ParamTy::new(param.index(), new_name.clone())),
            None => ty.clone(),
        },
        _ => ty.map_children(&mut |child| rename_ty_vars_simple(child, rename)),
    }
}

fn method_mentions_self_param(
    function: &baml_sdkgen_types::Function,
    self_param: &BaseName,
) -> bool {
    fn mentions(ty: &Ty, param: &BaseName) -> bool {
        match ty {
            Ty::TypeVar(var) => var.name() == param,
            Ty::AssociatedTypeProjection { .. } => true,
            _ => {
                let mut found = false;
                ty.visit_children(&mut |child| found = found || mentions(child, param));
                found
            }
        }
    }
    function
        .arguments
        .iter()
        .any(|arg| mentions(&arg.ty, self_param))
        || mentions(&function.return_type, self_param)
}
