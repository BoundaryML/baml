//! Select a safe, publicly callable Rust API before lowering an unsafe body.
//! Raw pointers and unsafe call obligations never cross into BAML.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    path::PathBuf,
};

use hir::{
    BlockCheckMode, UnsafeSource,
    def::{DefKind, Res},
    def_id::{CRATE_DEF_ID, DefId, LOCAL_CRATE, LocalDefId},
    intravisit::{self, Visitor},
};
use rustc_middle::ty::{self, Instance, TyCtxt, TypingEnv};
use rustc_span::{Symbol, sym};

use crate::baml_codegen::{Body, Expr, Function, Item, Stmt, Ty};
use crate::wrapper::Projection;
use crate::{E, Result};

#[path = "shim.rs"]
mod shim;

struct BodyScan<'tcx> {
    tcx: TyCtxt<'tcx>,
    unsafe_block: bool,
    reads_static: bool,
    calls: Vec<LocalDefId>,
}

impl<'tcx> Visitor<'tcx> for BodyScan<'tcx> {
    fn visit_block(&mut self, block: &'tcx hir::Block<'tcx>) {
        if matches!(
            block.rules,
            BlockCheckMode::UnsafeBlock(UnsafeSource::UserProvided)
        ) {
            self.unsafe_block = true;
        }
        intravisit::walk_block(self, block);
    }

    fn visit_expr(&mut self, e: &'tcx hir::Expr<'tcx>) {
        let callee = match e.kind {
            E::Path(ref path) => {
                if let Res::Def(DefKind::Static { .. }, id) = self
                    .tcx
                    .typeck(e.hir_id.owner.def_id)
                    .qpath_res(path, e.hir_id)
                {
                    self.reads_static |= id.is_local();
                }
                None
            }
            E::Call(fun, _) if let E::Path(ref path) = fun.kind => self
                .tcx
                .typeck(e.hir_id.owner.def_id)
                .qpath_res(path, fun.hir_id)
                .opt_def_id(),
            E::MethodCall(..) => self
                .tcx
                .typeck(e.hir_id.owner.def_id)
                .type_dependent_def_id(e.hir_id),
            E::Closure(c) => {
                self.visit_body(self.tcx.hir_body(c.body));
                None
            }
            _ => None,
        };
        if let Some(id) = callee.and_then(DefId::as_local)
            && matches!(self.tcx.def_kind(id), DefKind::Fn | DefKind::AssocFn)
        {
            self.calls.push(id);
        }
        intravisit::walk_expr(self, e);
    }
}

// Use the public re-export path, not a private module from def_path_str.
fn exports(tcx: TyCtxt<'_>, binary: bool) -> HashMap<LocalDefId, String> {
    let mut paths = HashMap::new();
    let mut modules = VecDeque::from([(CRATE_DEF_ID, String::new())]);
    let mut seen = HashSet::new();
    while let Some((module, prefix)) = modules.pop_front() {
        if !seen.insert(module) {
            continue;
        }
        for child in tcx.module_children_local(module) {
            if !(child.vis.is_public()
                || (binary && child.vis.is_accessible_from(LOCAL_CRATE.as_def_id(), tcx)))
            {
                continue;
            }
            let Res::Def(kind, id) = child.res else {
                continue;
            };
            let Some(local) = id.as_local() else { continue };
            let path = format!("{prefix}r#{}", child.ident.name);
            match kind {
                DefKind::Mod => modules.push_back((local, format!("{path}::"))),
                DefKind::Fn => {
                    paths.entry(local).or_insert(path);
                }
                DefKind::Struct | DefKind::Enum if binary => {
                    paths.entry(local).or_insert(path);
                }
                _ => {}
            }
        }
    }
    paths
}

#[derive(Clone, Copy, PartialEq)]
enum Scalar {
    U8,
    U32,
    Usize,
    I64,
    Bool,
    F64,
    ExitCode,
}

impl Scalar {
    fn rust(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U32 => "u32",
            Self::Usize => "usize",
            Self::I64 => "i64",
            Self::Bool => "bool",
            Self::F64 => "f64",
            Self::ExitCode => "::std::process::ExitCode",
        }
    }
    fn of(t: ty::Ty<'_>) -> Option<Self> {
        Some(match t.kind() {
            ty::Uint(ty::UintTy::U8) => Self::U8,
            ty::Uint(ty::UintTy::U32) => Self::U32,
            ty::Uint(ty::UintTy::Usize) => Self::Usize,
            ty::Int(ty::IntTy::I64) => Self::I64,
            ty::Bool => Self::Bool,
            ty::Float(ty::FloatTy::F64) => Self::F64,
            _ => return None,
        })
    }

    fn baml(self) -> Ty {
        match self {
            Self::Bool => Ty::Bool,
            Self::F64 => Ty::Float,
            Self::U8 | Self::U32 | Self::Usize | Self::I64 | Self::ExitCode => Ty::Int,
        }
    }

    fn input(self, name: &str) -> String {
        if self == Self::ExitCode {
            return format!("::std::process::ExitCode::from({})", Self::U8.input(name));
        }
        if matches!(self, Self::I64 | Self::Bool | Self::F64) {
            return name.to_owned();
        }
        let t = self.rust();
        format!("{t}::try_from({name}).expect(\"invalid {t} argument\")")
    }

    fn output(self, expr: &str) -> String {
        match self {
            Self::U8 | Self::U32 => format!("i64::from({expr})"),
            Self::Usize => format!("i64::try_from({expr}).expect(\"usize exceeds BAML int\")"),
            Self::I64 | Self::Bool | Self::F64 => expr.to_owned(),
            // ExitCode deliberately has no stable numeric accessor. Invert
            // its public From<u8> constructor without assuming its layout.
            Self::ExitCode => format!(
                "{{ let status = {expr}; i64::from((0..=u8::MAX).find(|&code| ::std::process::ExitCode::from(code) == status).expect(\"non-byte process status\")) }}"
            ),
        }
    }
}

#[derive(PartialEq)]
enum Param {
    Scalar(Scalar),
    Handle(String),
    CopyHandle(String),
    Bytes,
    Str,
}

impl Param {
    fn public_type(&self) -> Ty {
        match self {
            Self::Handle(name) | Self::CopyHandle(name) => Ty::Named(name.clone()),
            Self::Bytes => Ty::Array(Box::new(Ty::Int)),
            Self::Str => Ty::String,
            Self::Scalar(s) => s.baml(),
        }
    }
}

struct Api {
    path: String,
    count: bool,
    params: Vec<Param>,
    result: Scalar,
    optional: bool,
}

impl Api {
    fn new(tcx: TyCtxt<'_>, id: LocalDefId, path: &str, count: bool) -> Option<Self> {
        if tcx.generics_of(id).requires_monomorphization(tcx) {
            return None;
        }
        let inst = Instance::mono(tcx, id.to_def_id());
        let sig = tcx
            .try_instantiate_and_normalize_erasing_regions(
                inst.args,
                TypingEnv::fully_monomorphized(),
                tcx.fn_sig(id),
            )
            .ok()?;
        let sig = tcx.instantiate_bound_regions_with_erased(sig);
        if sig.safety().is_unsafe() {
            return None;
        }
        let mut params = Vec::new();
        for ty in sig.inputs() {
            params.push(match ty.kind() {
                ty::Ref(_, inner, hir::Mutability::Not) if inner.is_str() => Param::Str,
                ty::Ref(_, inner, hir::Mutability::Not)
                    if matches!(inner.kind(), ty::Slice(byte) if *byte == tcx.types.u8) => Param::Bytes,
                _ => Param::Scalar(Scalar::of(*ty)?),
            });
        }
        let (output, optional) = match sig.output().kind() {
            _ if count => (tcx.types.usize, false),
            ty::Adt(def, args) if Some(def.did()) == tcx.lang_items().option_type() => {
                (args.type_at(0), true)
            }
            _ => (sig.output(), false),
        };
        Some(Self {
            path: path.into(),
            count,
            params,
            result: Scalar::of(output)?,
            optional,
        })
    }

    fn emit(&self, tcx: TyCtxt<'_>, name: &str, package: &str) -> Result<Vec<Item>> {
        let mut rust = Vec::new();
        for (i, param) in self.params.iter().enumerate() {
            let var = format!("arg{i}");
            rust.push(match param {
                Param::Scalar(s) => s.input(&var),
                Param::Handle(_) | Param::CopyHandle(_) => format!("&{var}.0"),
                Param::Bytes | Param::Str => var,
            });
        }
        let alias = source_alias(tcx);
        let call = format!("{alias}::{}({})", self.path, rust.join(", "));
        let call = if self.count {
            format!("::core::iter::Iterator::count({call})")
        } else {
            call
        };
        let expr = if self.optional {
            format!("{call}.map(|value| {})", self.result.output("value"))
        } else {
            self.result.output(&call)
        };
        let result = if self.optional {
            Ty::Optional(Box::new(self.result.baml()))
        } else {
            self.result.baml()
        };
        bridge(tcx, package, name, &self.path, &self.params, result, expr)
    }
}

fn source_alias(tcx: TyCtxt<'_>) -> String {
    format!("source_{:x}", tcx.stable_crate_id(LOCAL_CRATE).as_u64())
}

fn bridge(
    tcx: TyCtxt<'_>,
    package: &str,
    name: &str,
    path: &str,
    params: &[Param],
    result: Ty,
    expr: String,
) -> Result<Vec<Item>> {
    let bridge = format!("__port_native_{name}");
    let mut record = vec![
        package.to_owned(),
        source_alias(tcx),
        format!("{{ {expr} }}"),
    ];
    record.extend(tcx.sess.config.iter().filter_map(|&(key, value)| {
        if key == sym::feature {
            value.map(|s| s.to_string())
        } else {
            None
        }
    }));
    let dir = PathBuf::from(env::var_os("BAML_PORT_DIR").ok_or("missing port directory")?);
    fs::write(dir.join(format!("{bridge}.bridge")), record.join("\0"))
        .map_err(|e| e.to_string())?;
    let mut public = Vec::new();
    let mut native = Vec::new();
    let mut args = Vec::new();
    let public_type = |ty: &Ty| match ty {
        Ty::Uint8Array => Ty::Array(Box::new(Ty::Int)),
        _ => ty.clone(),
    };
    for (i, param) in params.iter().enumerate() {
        let var = format!("arg{i}");
        let ty = if *param == Param::Bytes {
            Ty::Uint8Array
        } else {
            param.public_type()
        };
        let arg = Expr::var(&var);
        args.push(if *param == Param::Bytes {
            Expr::var("uint8array").method("from_array", vec![arg])
        } else {
            arg
        });
        public.push((var.clone(), public_type(&ty)));
        native.push((var, ty));
    }
    let call = Expr::var(&bridge).call(args);
    let value = if matches!(result, Ty::Uint8Array) {
        call.method("to_array", vec![])
    } else {
        call
    };
    let output = public_type(&result);
    Ok(vec![
        Item::Comment(format!("Native: {}::{path}", tcx.crate_name(LOCAL_CRATE))),
        Item::Function(Function {
            name: bridge,
            params: native,
            result,
            body: Body::Rust(Some("port".into())),
        }),
        Item::Function(Function {
            name: name.into(),
            params: public,
            result: output,
            body: Body::Block(vec![Stmt::Return(value)]),
        }),
    ])
}

pub fn codec(tcx: TyCtxt<'_>, projection: Projection, prefix: &str) -> Result<Vec<Item>> {
    let package = env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?;
    if env::var("BAML_PORT_BSTR").as_deref() != Ok(package.as_str()) {
        return Err("expected registered bstr source".into());
    }
    let alias = source_alias(tcx);
    let (method, expr, input, output) = match projection {
        Projection::EscapeDisplay => (
            "escape_bytes",
            format!("{alias}::ByteSlice::escape_bytes(arg0).to_string()"),
            Param::Bytes,
            Ty::String,
        ),
        Projection::Unescape => (
            "unescape_bytes",
            format!("<Vec<u8> as {alias}::ByteVec>::unescape_bytes(arg0)"),
            Param::Str,
            Ty::Uint8Array,
        ),
        _ => return Err("invalid codec projection".into()),
    };
    let name = format!("{prefix}{method}");
    bridge(tcx, &package, &name, method, &[input], output, expr)
}

pub struct Boundaries<'tcx> {
    shim: shim::Plan<'tcx>,
    tcx: TyCtxt<'tcx>,
    native: bool,
    package: String,
    exports: HashMap<LocalDefId, String>,
    bodies: HashMap<LocalDefId, BodyScan<'tcx>>,
    registry: HashMap<LocalDefId, &'static str>,
}

impl<'tcx> Boundaries<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>, builtins: &crate::Builtins, entries: Vec<LocalDefId>) -> Self {
        let cargo = env::var_os("BAML_PORT_DIR").is_some();
        let native = cargo;
        let package = env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        let registered = cargo
            && env::var("BAML_PORT_PREFER_BUILTINS").as_deref() == Ok("1")
            && env::var("BAML_PORT_MEMCHR").is_ok_and(|path| path == package);
        let binary = cargo
            && env::var_os("BAML_PORT_BINARY").is_some()
            && env::var_os("BAML_PORT_ITEM").is_none();
        let mut exports = if native {
            exports(tcx, binary)
        } else {
            HashMap::new()
        };
        let shim = if binary {
            shim::Plan::discover(tcx, &exports, builtins, entries)
        } else {
            shim::Plan::default()
        };
        if binary {
            exports.clear();
        }
        // Resolve the pinned crates.io export once. Calls are keyed by DefId,
        // including when the dependency or the import was renamed.
        let mut registry = HashMap::new();
        if registered {
            for (function, method) in [("memchr", "index_of"), ("memrchr", "last_index_of")] {
                for child in tcx.module_children_local(CRATE_DEF_ID) {
                    if child.ident.name == Symbol::intern(function)
                        && let Res::Def(DefKind::Fn, id) = child.res
                        && let Some(local) = id.as_local()
                    {
                        registry.insert(local, method);
                    }
                }
            }
        }
        Self {
            shim,
            tcx,
            native,
            package,
            exports,
            bodies: HashMap::new(),
            registry,
        }
    }

    fn api(&self, id: LocalDefId) -> Option<Api> {
        Api::new(self.tcx, id, self.exports.get(&id)?, false)
    }

    pub fn opaque(&self) -> HashMap<ty::Ty<'tcx>, String> {
        self.shim.opaque.clone()
    }

    pub fn entry_handler(
        &mut self,
        cx: &mut crate::Lower<'_, 'tcx>,
        items: &mut Vec<Item>,
    ) -> Result<()> {
        self.shim.entry_handler(cx, items, &self.package)
    }

    pub fn finish(
        self,
        items: &mut Vec<Item>,
        copies: &std::collections::BTreeSet<String>,
    ) -> Result<()> {
        self.shim.finish(self.tcx, items, &self.package, copies)
    }

    pub fn adapter(
        &mut self,
        cx: &crate::Lower<'_, 'tcx>,
        name: &str,
        count: bool,
    ) -> Result<Option<Vec<Item>>> {
        let root = cx.instance.def_id().expect_local();
        // Constants and statics lower to BAML; they have no native signature
        // to bind.
        if matches!(
            self.tcx.def_kind(root),
            DefKind::Const { .. } | DefKind::AssocConst { .. } | DefKind::Static { .. }
        ) {
            return Ok(None);
        }
        if self.shim.functions.contains_key(&root) {
            return self.shim.emit(cx, root, name, &self.package).map(Some);
        }
        if count {
            let api = self
                .exports
                .get(&root)
                .and_then(|path| Api::new(self.tcx, root, path, true))
                .ok_or_else(|| {
                    format!(
                        "cannot bind iterator count for `{}`",
                        self.tcx.def_path_str(root.to_def_id())
                    )
                })?;
            return api.emit(self.tcx, name, &self.package).map(Some);
        }
        if let Some(method) = self.registry.get(&root)
            && let Some(api) = self.api(root)
            && api.params == [Param::Scalar(Scalar::U8), Param::Bytes]
            && api.result == Scalar::Usize
            && api.optional
        {
            return Ok(Some(vec![
                Item::Comment(format!(
                    "Registry: memchr 2.8.3 {} -> array.{method}",
                    self.tcx.item_name(root.to_def_id())
                )),
                Item::Function(Function {
                    name: name.into(),
                    params: vec![
                        ("needle".into(), Ty::Int),
                        ("bytes".into(), Ty::Array(Box::new(Ty::Int))),
                    ],
                    result: Ty::Optional(Box::new(Ty::Int)),
                    body: Body::Block(vec![Stmt::Return(
                        Expr::var("bytes").method(method, vec![Expr::var("needle")]),
                    )]),
                }),
            ]));
        }
        if !self.native {
            return Ok(None);
        }
        let tcx = self.tcx;
        if tcx
            .fn_sig(root)
            .instantiate_identity()
            .skip_binder()
            .safety()
            .is_unsafe()
        {
            return Err(format!(
                "cannot expose unsafe function `{}`; select a safe public caller",
                tcx.def_path_str(root.to_def_id())
            ));
        }
        let mut stack = vec![root];
        let mut visited = HashSet::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id)
                || (id != root && (self.shim.functions.contains_key(&id) || self.api(id).is_some()))
            {
                continue;
            }
            let info = self.bodies.entry(id).or_insert_with(|| {
                let mut info = BodyScan {
                    tcx,
                    unsafe_block: false,
                    reads_static: false,
                    calls: Vec::new(),
                };
                if let Some(body) = tcx.hir_maybe_body_owned_by(id) {
                    info.visit_body(body);
                }
                info
            });
            if info.unsafe_block {
                let api = self.api(root).ok_or_else(|| format!(
                    "cannot expose `{}`: unsafe code in `{}` requires a safe public library function with a supported signature",
                    tcx.def_path_str(root.to_def_id()), tcx.def_path_str(id.to_def_id())
                ))?;
                return api.emit(tcx, name, &self.package).map(Some);
            }
            stack.extend_from_slice(&info.calls);
        }
        Ok(None)
    }
}
