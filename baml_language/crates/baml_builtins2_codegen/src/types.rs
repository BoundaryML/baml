#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinPipeline {
    Vm,
    Io,
}

pub struct NativeBuiltin {
    pub path: String,
    pub namespace: String,
    pub class_segment: Option<String>,
    pub fn_name: String,
    pub params: Vec<Param>,
    pub return_type: BamlType,
    pub generics: Vec<String>,
    pub receiver: Option<Receiver>,
    pub vm_usage: VmUsage,
    pub may_yield: bool,
    pub pipeline: BuiltinPipeline,
    pub throws: Vec<String>,
    pub source_file: String,
}

impl NativeBuiltin {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmUsage {
    None,
    MutRef,
}

pub struct Param {
    pub name: String,
    pub ty: BamlType,
}

pub struct Receiver {
    pub class_name: String,
    pub namespace: String,
    pub instance_backed: bool,
    pub rust_type: Option<baml_base::RustPayloadKind>,
    pub class_generics: Vec<String>,
    pub receiver_type: ReceiverType,
    pub builtin: bool,
}

impl Receiver {
    pub fn builtin_name(&self) -> &str {
        if self.builtin { &self.class_name } else { "" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReceiverType {
    Static,
    RefSelf,
}
impl ReceiverType {
    pub fn is_static(&self) -> bool {
        matches!(self, Self::Static)
    }
}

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
    Generic(String),
    Uint8Array,
    Named(String),
    Enum(NativeEnum),
    Union(Vec<BamlType>),
    StringLiteral(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeEnum {
    pub path: String,
    pub variants: Vec<String>,
}

impl NativeEnum {
    pub fn name(&self) -> &str {
        self.path.rsplit('.').next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone)]
pub struct NativeClassField {
    pub name: String,
    pub field_type: BamlType,
    pub index: usize,
}

#[derive(Debug, Clone)]
pub struct NativeClassDef {
    pub name: String,
    pub namespace_prefix: String,
    pub generic_params: Vec<String>,
    pub body: NativeClassBody,
    pub source_file: String,
}

#[derive(Debug, Clone)]
pub enum NativeClassBody {
    Fields(Vec<NativeClassField>),
    RustType(baml_base::RustPayloadKind),
}

impl NativeClassDef {
    pub fn fields(&self) -> &[NativeClassField] {
        match &self.body {
            NativeClassBody::Fields(fields) => fields,
            NativeClassBody::RustType(_) => &[],
        }
    }
}

#[cfg(test)]
mod tests {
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
                pipeline: super::BuiltinPipeline::Vm,
                throws: Vec::new(),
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
