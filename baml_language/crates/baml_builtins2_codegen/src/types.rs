/// Which pipeline a builtin belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinPipeline {
    /// `$rust_function` — synchronous, runs inline in VM.
    Vm,
    /// `$rust_io_function` — asynchronous, dispatched via engine.
    Io(IoCallers),
}

/// Who calls a `$rust_io_function`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoCallers {
    /// Hosts as well as the running engine: `RuntimeIo` has a method for it.
    Hosts,
    /// Only the running engine (`//baml:runtime_only`): it takes state only
    /// the runtime builds as an ordinary argument, which no `RuntimeIo`
    /// method can stand for. Codegen requires the directive of exactly such
    /// a builtin.
    RuntimeOnly,
}

/// A single extracted `$rust_function` or `$rust_io_function` builtin.
pub struct NativeBuiltin {
    /// Dotted path: e.g. `"baml.Array.length"`, `"baml.deep_copy"`, `"baml.sys.argv"`
    pub path: String,
    /// The declaring namespace (no package, no class): `"fs"` for
    /// `baml.fs.File.read`, `""` for a top-level class or item.
    /// Carried STRUCTURALLY from extraction — the `path` alone cannot be
    /// split, because an impl-block class segment embeds the interface
    /// target as the native key spells it — a written `root.` as the
    /// package's fixed name — which may itself be dotted
    /// (`baml.io.Read$for$File`).
    pub namespace: String,
    /// The full class segment (`Class` or `{iface}$for${Class}`) for a
    /// method; `None` for a free item. Same structural-carry rationale as
    /// [`Self::namespace`].
    pub class_segment: Option<String>,
    /// Rust function name derived from path (dots → underscores, lowercased):
    /// e.g. `"baml_array_length"`, `"baml_deep_copy"`, `"baml_sys_argv"`
    pub fn_name: String,
    /// Non-self/receiver parameters only.
    pub params: Vec<Param>,
    pub return_type: BamlType,
    /// Generic type parameters declared on the function or class (e.g. `["T"]`).
    pub generics: Vec<String>,
    /// None for free functions; Some for methods with a `self` receiver.
    pub receiver: Option<Receiver>,
    /// How the method uses the VM parameter, determined by `//baml:vm` or `//baml:mut_vm`
    /// directives. Mutually exclusive with `ReceiverType::MutSelf` (enforced at extraction time).
    pub vm_usage: VmUsage,
    /// When true, the trait method returns `NativeCallResult` directly instead of
    /// `Result<T, VmRustFnError>`. Set by `//baml:may_yield` directive.
    pub may_yield: bool,
    /// When true, the builtin is treated as fallible (the trait method returns
    /// `Result<T, VmRustFnError>`) even if it declares `throws never`. Set by the
    /// `//baml:fallible` directive — for builtins that can raise a *panic*
    /// (e.g. `AllocFailure`) rather than a catchable `throws` error.
    pub fallible: bool,
    /// Generate a lock-free receiver accessor twin.
    pub local_twin: bool,
    /// Which pipeline this builtin belongs to.
    pub pipeline: BuiltinPipeline,
    /// The `throws` clause:
    /// - `None` — no clause declared (a compiler error for builtins).
    /// - `Some([])` — `throws never`: declares the builtin throws nothing.
    /// - `Some([cats])` — error categories, e.g. `["Io", "Timeout"]`; the
    ///   builtin is fallible.
    pub throws: Option<Vec<String>>,
    /// Virtual path of the `.baml` source file (e.g. `"<builtin>/baml/ns_fs/fs.baml"`).
    pub source_file: String,
}

impl NativeBuiltin {
    /// Derive the `SysOp` enum variant name from the path.
    /// `"baml.fs.open"` → `"BamlFsOpen"`, `"baml.fs.File.read"` → `"BamlFsFileRead"`,
    /// `"baml.env.get"` → `"BamlEnvGet"`, `"ai.Prompt.text"` → `"AiPromptText"`.
    /// An impl-block method path (`baml.random.Rng$for$SystemRandom.random`)
    /// treats `$` as a word boundary → `"BamlRandomRngForSystemRandomRandom"`.
    pub fn sys_op_variant_name(&self) -> String {
        self.path
            .split(['.', '$'])
            .flat_map(|segment| {
                segment.split('_').map(|word| {
                    let mut chars = word.chars();
                    match chars.next() {
                        None => String::new(),
                        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
                    }
                })
            })
            .collect()
    }
}

/// How a native method accesses the VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmUsage {
    /// No `vm` parameter.
    None,
    /// Immutable borrow: `vm: &BexVm` (from `//baml:vm`).
    Ref,
    /// Mutable borrow: `vm: &mut BexVm` (from `//baml:mut_vm`).
    MutRef,
}

/// A single non-receiver parameter.
pub struct Param {
    pub name: String,
    pub ty: BamlType,
}

/// Receiver (the `self` parameter) of a method.
pub struct Receiver {
    /// The class name (e.g. `"Array"`, `"Map"`, `"String"`, `"Pdf"`).
    pub class_name: String,
    /// Dotted namespace of the class, relative to the `baml` package
    /// (e.g. `"time"`, `"media"`, `""` for a root-level class). Used to build
    /// the `view::<ns>::<Class>` path when the receiver is passed as a view.
    pub namespace: String,
    /// Whether the class has a generated `view::` struct: it is backed by
    /// `Object::Instance` with declared fields (`time.Instant`, the media
    /// classes) or by `Object::RustInstance` (a rust class). False for
    /// dedicated-variant types (`Array`/`Map`/`String`/`Uint8Array`), opaque
    /// classes (`Future`), and primitives — those keep a type-erased `&Value`
    /// receiver.
    pub instance_backed: bool,
    /// A rust class: the receiver is an `Object::RustInstance`.
    pub rust_class: bool,
    /// Generic type parameters of the class (e.g. `["T"]` for `Array<T>`).
    pub class_generics: Vec<String>,
    pub receiver_type: ReceiverType,
    /// Whether the receiver may be one of the builtins the glue special-cases
    /// by class name (the containers, `String`, the numeric companions, the
    /// media classes). Those all live in the `baml` package, so a same-named
    /// class of another package (`reflect.Array`, `reflect.Map`) is not one.
    pub builtin: bool,
}

impl Receiver {
    /// The class name builtin-receiver handling matches on: the class name
    /// when the receiver may be a builtin ([`Self::builtin`]), else `""`,
    /// which no builtin is called.
    pub fn builtin_name(&self) -> &str {
        if self.builtin { &self.class_name } else { "" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReceiverType {
    /// Static method: no `self` parameters.
    /// The receiver is set for dispatch routing but the generated trait method and
    /// glue should not include a receiver parameter.
    Static,
    /// Instance method: has `&self` parameter.
    RefSelf,
    /// Instance method with `//baml:mut_self` annotation.
    /// Rust binding gets `&mut self` parameter.
    MutSelf,
}
impl ReceiverType {
    pub fn is_static(&self) -> bool {
        matches!(self, Self::Static)
    }
    pub fn is_mut(&self) -> bool {
        matches!(self, Self::MutSelf)
    }
}

/// BAML type extracted from a type expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BamlType {
    String,
    Int,
    Bigint,
    Float,
    Bool,
    Null,
    List(Box<BamlType>),
    Tuple(Vec<BamlType>),
    Map(Box<BamlType>, Box<BamlType>),
    Optional(Box<BamlType>),
    /// A generic type parameter like `T`, `K`, `V`.
    Generic(String),
    /// `Uint8Array` (binary data) type.
    Uint8Array,
    /// Some other named type (class reference, path type).
    Named(String),
    /// A stdlib enum, resolved from the path naming it.
    Enum(NativeEnum),
    /// A union that is not `T?` (`"start" | "end"`, `string | ScanOptions`,
    /// `string | null | Default`), its members in declaration order. Wherever
    /// no typed enum stands for it, it is erased.
    Union(Vec<BamlType>),
    /// A string literal member of a [`Self::Union`].
    StringLiteral(String),
}

/// A stdlib enum a builtin's signature names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeEnum {
    /// Its dotted path: `ai.internal.OutputFormatDefault`.
    pub path: String,
    /// Its variants, in declaration order.
    pub variants: Vec<String>,
}

impl NativeEnum {
    /// Its bare name: `OutputFormatDefault`.
    pub fn name(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or(&self.path)
    }
}

/// A single field of a builtin class.
#[derive(Debug, Clone)]
pub struct NativeClassField {
    /// Field name as it appears in the `.baml` source (e.g. `"_data"`, `"message"`).
    pub name: String,
    /// BAML type of the field.
    pub field_type: BamlType,
    /// Positional index in the `Instance.fields` Vec (0-based, matches emission order).
    pub index: usize,
}

/// A builtin class definition extracted from a `.baml` stdlib file.
#[derive(Debug, Clone)]
pub struct NativeClassDef {
    /// Simple class name (e.g. `"Pdf"`, `"InvalidArgument"`).
    pub name: String,
    /// Dotted namespace prefix (e.g. `"baml.media"`, `"baml.errors"`, `"baml"`).
    pub namespace_prefix: String,
    /// Generic type parameters (e.g. `["T"]` for `Array<T>`).
    pub generic_params: Vec<String>,
    pub body: NativeClassBody,
    /// Virtual path of the `.baml` source file (e.g. `"<builtin>/baml/ns_fs/fs.baml"`).
    pub source_file: String,
}

/// What a builtin class holds: fields, or Rust-owned state in their place.
#[derive(Debug, Clone)]
pub enum NativeClassBody {
    /// Fields in declaration order.
    Fields(Vec<NativeClassField>),
    /// A rust class: an `Object::RustInstance`, whose state's type is at the
    /// class's path in `bex_vm_types::payload` ([`NativeClassDef::payload_type`]).
    Rust,
}

impl NativeClassDef {
    /// The fields, of which a rust class has none.
    pub fn fields(&self) -> &[NativeClassField] {
        match &self.body {
            NativeClassBody::Fields(fields) => fields,
            NativeClassBody::Rust => &[],
        }
    }

    /// The Rust path of a rust class's state type, which is the class's
    /// BAML path under `bex_vm_types::payload`:
    /// `bex_vm_types::payload::baml::regex::Regex` for `baml.regex.Regex`.
    pub fn payload_type(&self) -> String {
        let mut path = String::from("bex_vm_types::payload");
        for segment in self.namespace_prefix.split('.').chain([self.name.as_str()]) {
            path.push_str("::");
            if syn::parse_str::<syn::Ident>(segment).is_err() {
                path.push_str("r#");
            }
            path.push_str(segment);
        }
        path
    }
}

#[cfg(test)]
mod tests {
    /// The variant scheme treats `.` and `$` alike as word boundaries, so an
    /// impl-block path camel-cases through its `$for$` segment — the enum
    /// arms the generated dispatch tables and hand-written glue key on.
    #[test]
    fn sys_op_variant_name_splits_on_dots_and_dollars() {
        let variant = |path: &str| {
            super::NativeBuiltin {
                path: path.to_string(),
                namespace: String::new(),
                class_segment: None,
                fn_name: String::new(),
                params: Vec::new(),
                return_type: super::BamlType::Null,
                generics: Vec::new(),
                receiver: None,
                vm_usage: super::VmUsage::None,
                may_yield: false,
                fallible: false,
                local_twin: false,
                pipeline: super::BuiltinPipeline::Vm,
                throws: None,
                source_file: String::new(),
            }
            .sys_op_variant_name()
        };
        assert_eq!(variant("baml.fs.open"), "BamlFsOpen");
        assert_eq!(variant("baml.env.get"), "BamlEnvGet");
        assert_eq!(
            variant("baml.random.Rng$for$SystemRandom.random"),
            "BamlRandomRngForSystemRandomRandom"
        );
        assert_eq!(
            variant("baml.fs.baml.io.Read$for$File.read"),
            "BamlFsBamlIoReadForFileRead"
        );
    }
}
