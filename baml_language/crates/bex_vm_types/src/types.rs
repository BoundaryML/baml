#![allow(unsafe_code)]
mod cell;
mod class;
mod const_value;
mod containers;
mod decl_path;
mod enums;
mod function;
mod future;
mod instance;
mod interface;
mod object;
mod owner;
mod package;
mod rust_instance;
mod type_alias;
mod type_value;
mod value;

use std::collections::{BTreeSet, HashMap, HashSet};

pub use baml_type::DeclarationName;
use borsh::{BorshDeserialize, BorshSerialize};
pub use cell::*;
pub use class::*;
pub use const_value::*;
pub use containers::*;
pub use decl_path::*;
pub use enums::*;
pub use function::*;
pub use future::*;
use indexmap::IndexMap;
pub use instance::*;
pub use interface::*;
pub use object::*;
pub use owner::*;
pub use package::*;
pub use rust_instance::*;
pub use tokio_util::sync::CancellationToken;
pub use type_alias::*;
pub use type_value::*;
pub use value::*;

use crate::{
    heap_ptr::HeapPtr,
    indexable::{GlobalIndex, ObjectIndex, ObjectPool},
};

pub mod type_tags {
    pub use baml_type::typetag::*;
}

#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct Program {
    pub objects: ObjectPool,

    pub globals: Vec<ConstValue>,

    pub packages: Vec<ProgramPackage>,
    pub init_order: Vec<u32>,
    pub root: u32,

    #[borsh(skip)]
    pub source_content_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid program: {0}")]
pub struct InvalidProgram(pub String);

impl Program {
    #[must_use]
    pub fn linked_id(&self) -> Option<[u8; 16]> {
        let packages = self
            .packages
            .iter()
            .map(|package| {
                Some(crate::identity::LinkedPackage {
                    unit: package.metadata.as_ref()?.compilation_unit_hash,
                    edges: &package.edges,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(crate::identity::linked_program_id(self.root, &packages))
    }

    pub fn set_build(&mut self, build: Option<btel_types::BuildRecord>) {
        for package in &mut self.packages {
            package.build = None;
        }
        if let Some(root) = self.packages.get_mut(self.root as usize) {
            root.build = build;
        }
    }

    #[must_use]
    pub fn build(&self) -> Option<&btel_types::BuildRecord> {
        self.packages.get(self.root as usize)?.build.as_ref()
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn host_declaration_names(&self) -> HostDeclarationNames<'_> {
        let mut by_object = HashMap::new();
        for (spelling, package) in self.root_viewpoint() {
            for (path, object) in [
                &package.classes,
                &package.enums,
                &package.interfaces,
                &package.type_aliases,
            ]
            .into_iter()
            .flat_map(IndexMap::iter)
            {
                by_object
                    .entry(object.raw())
                    .or_insert_with(|| path.under(spelling));
            }
        }
        HostDeclarationNames {
            program: self,
            by_object,
        }
    }

    pub fn function_name(&self, index: ObjectIndex) -> Option<String> {
        let Object::Function(function) = &self.objects[index] else {
            return None;
        };
        let owner = self.package_placing(index);
        Some(function.identity.render(owner.map(|package| &package.name)))
    }

    pub fn package_placing(&self, index: ObjectIndex) -> Option<&ProgramPackage> {
        let raw = u32::try_from(index.raw()).ok()?;
        self.packages
            .iter()
            .find(|package| package.objects.contains(&raw))
    }

    pub fn validate(&self) -> Result<(), InvalidProgram> {
        let invalid = |message: String| InvalidProgram(message);
        let object_count = self.objects.len();
        let object = |index: ObjectIndex, role: &str| -> Result<&Object, InvalidProgram> {
            self.objects.get(index.raw()).ok_or_else(|| {
                invalid(format!(
                    "{role} names object {} of {object_count}",
                    index.raw()
                ))
            })
        };
        let function =
            |index: ObjectIndex, role: &str, is_body: bool| -> Result<(), InvalidProgram> {
                match object(index, role)? {
                    Object::Function(function) if function.is_interface_body() == is_body => Ok(()),
                    other => Err(invalid(format!(
                        "{role} names a {:?} object where {} is required",
                        ObjectType::of(other),
                        if is_body {
                            "an interface body"
                        } else {
                            "a function"
                        }
                    ))),
                }
            };

        for (index, pooled) in self.objects.iter().enumerate() {
            if let Object::Class(class) = pooled
                && let Some(cleanup) = &class.cleanup
            {
                function(
                    cleanup.function,
                    &format!("class object {index} finalizer"),
                    true,
                )?;
            }
            if let Object::Function(function) = pooled
                && matches!(function.identity, FunctionIdentity::Entry(_))
            {
                return Err(invalid(format!(
                    "function object {index} is an entry trampoline, which the VM synthesizes and \
                     no executable carries"
                )));
            }
        }

        let package_count = self.packages.len();
        if self.root as usize >= package_count {
            return Err(invalid(format!(
                "the root is package {} of {package_count}",
                self.root
            )));
        }
        let mut placed: Vec<&ProgramPackage> = self.packages.iter().collect();
        placed.sort_by_key(|package| (package.objects.start, package.objects.end));
        let mut next = 0u32;
        for package in placed {
            let objects = &package.objects;
            if objects.start != next || objects.end < objects.start {
                return Err(invalid(format!(
                    "package `{}` places objects {}..{} where {next} was expected next",
                    package.name, objects.start, objects.end
                )));
            }
            next = objects.end;
        }
        if next as usize > object_count {
            return Err(invalid(format!(
                "the packages place {next} objects of {object_count}"
            )));
        }
        let mut language_packages = HashSet::new();
        for package in &self.packages {
            let name = &package.name;
            if let PackageKind::Language(language) = package.kind
                && !language_packages.insert(language)
            {
                return Err(invalid(format!(
                    "package `{name}` is a second `{}` language package",
                    language.manifest_name()
                )));
            }
            let placed_here = |index: ObjectIndex, role: &str| -> Result<(), InvalidProgram> {
                let raw = u32::try_from(index.raw()).expect("object pools fit u32");
                if package.objects.contains(&raw) {
                    Ok(())
                } else {
                    Err(invalid(format!(
                        "{role} names object {raw}, which the package did not place"
                    )))
                }
            };
            if let Some(index) = package.init {
                function(index, &format!("package `{name}` `$init`"), false)?;
                placed_here(index, &format!("package `{name}` `$init`"))?;
            }
            for (path, ordinal) in &package.globals {
                let slot = package.slot_base.raw() + *ordinal as usize;
                if let Some(ConstValue::Object(index)) = self.globals.get(slot) {
                    placed_here(*index, &format!("package `{name}` cell `{path}`"))?;
                }
            }
            let mut edge_names = HashSet::new();
            for edge in &package.edges {
                if edge.target as usize >= package_count {
                    return Err(invalid(format!(
                        "package `{name}` edge `{}` names package {} of {package_count}",
                        edge.name, edge.target
                    )));
                }
                if !edge_names.insert(&edge.name) {
                    return Err(invalid(format!(
                        "package `{name}` reaches two packages as `{}`",
                        edge.name
                    )));
                }
            }
            let declarations = |kind: &str,
                                table: &IndexMap<LocalName, ObjectIndex>,
                                holds: fn(&Object) -> bool|
             -> Result<(), InvalidProgram> {
                for (item, &index) in table {
                    let role = format!("package `{name}` {kind} `{item}`");
                    let pooled = object(index, &role)?;
                    if !holds(pooled) {
                        return Err(invalid(format!(
                            "{role} names a {:?} object",
                            ObjectType::of(pooled)
                        )));
                    }
                    placed_here(index, &role)?;
                }
                Ok(())
            };
            declarations("class", &package.classes, |object| {
                matches!(object, Object::Class(_))
            })?;
            declarations("enum", &package.enums, |object| {
                matches!(object, Object::Enum(_))
            })?;
            declarations("interface", &package.interfaces, |object| {
                matches!(object, Object::Interface(_))
            })?;
            declarations("type alias", &package.type_aliases, |object| {
                matches!(object, Object::TypeAlias(_))
            })?;
            for (&interface, rules) in &package.impl_rules {
                let role = format!("package `{name}` implements object {}", interface.raw());
                if !matches!(object(interface, &role)?, Object::Interface(_)) {
                    return Err(invalid(format!("{role}, which is not an interface")));
                }
                for rule in rules {
                    if rule.interface_head != interface {
                        return Err(invalid(format!(
                            "{role} with a rule whose head is object {}",
                            rule.interface_head.raw()
                        )));
                    }
                    for (method, body) in &rule.methods {
                        function(body.fqn, &format!("{role}, method `{method}`,"), true)?;
                    }
                }
            }
            if let Some(init) = package.init {
                function(init, &format!("package `{name}` `$init`"), false)?;
            }
            for (path, &ordinal) in &package.globals {
                if !path.owns_global_slot() {
                    return Err(invalid(format!(
                        "package `{name}` slots {path}, which owns no cell"
                    )));
                }
                let slot = package.slot_base.raw() + ordinal as usize;
                let Some(cell) = self.globals.get(slot) else {
                    return Err(invalid(format!(
                        "package `{name}` slots {path} at cell {slot} of {}",
                        self.globals.len()
                    )));
                };
                match path {
                    DeclPath::Function(_) | DeclPath::InterfaceBody(_) => {
                        let ConstValue::Object(index) = cell else {
                            return Err(invalid(format!(
                                "package `{name}` cell for {path} holds no object"
                            )));
                        };
                        function(
                            *index,
                            &format!("package `{name}` cell for {path}"),
                            matches!(path, DeclPath::InterfaceBody(_)),
                        )?;
                    }
                    DeclPath::Let(_) => {}
                    DeclPath::Class(_)
                    | DeclPath::Enum(_)
                    | DeclPath::Interface(_)
                    | DeclPath::TypeAlias(_) => {
                        unreachable!("a type owns no cell: checked above")
                    }
                }
            }
        }

        let with_init: BTreeSet<usize> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, package)| package.init.is_some())
            .map(|(ordinal, _)| ordinal)
            .collect();
        let mut ordered = BTreeSet::new();
        for &ordinal in &self.init_order {
            let ordinal = ordinal as usize;
            if ordinal >= package_count {
                return Err(invalid(format!(
                    "the init order names package {ordinal} of {package_count}"
                )));
            }
            if !ordered.insert(ordinal) {
                return Err(invalid(format!(
                    "the init order names package {ordinal} twice"
                )));
            }
        }
        if ordered != with_init {
            return Err(invalid(
                "the init order is not exactly the packages with an `$init`".to_string(),
            ));
        }

        for (slot, cell) in self.globals.iter().enumerate() {
            if let ConstValue::Object(index) = cell {
                object(*index, &format!("cell {slot}"))?;
            }
        }

        for (index, pooled) in self.objects.iter().enumerate() {
            let role = format!("object {index}");
            let mut failure = None;
            crate::head_walk::visit_object_heads(pooled, &mut |head| {
                if failure.is_some() {
                    return;
                }
                let tag = head.tag();
                let bound = tag
                    .static_index()
                    .and_then(|declaration| self.objects.get(declaration))
                    .is_some_and(|declaration| declaration.declaration_tag() == Some(tag));
                if !bound {
                    failure = Some(invalid(format!(
                        "{role} carries a head with tag {tag:?}, which names no declaration"
                    )));
                }
            });
            if let Some(failure) = failure {
                return Err(failure);
            }
            match pooled {
                Object::Function(function) => {
                    crate::relink::visit_index_operands_ref(function, |operand| {
                        if failure.is_some() {
                            return;
                        }
                        let in_range = match operand {
                            crate::relink::IndexOperandRef::Object(index) => {
                                index.raw() < object_count
                            }
                            crate::relink::IndexOperandRef::Global(slot) => {
                                slot.raw() < self.globals.len()
                            }
                        };
                        if !in_range {
                            failure = Some(invalid(format!(
                                "{role} (function `{}`) references an operand outside the program",
                                function.name()
                            )));
                        }
                    });
                    if let Some(failure) = failure {
                        return Err(failure);
                    }
                    for instruction in &function.bytecode.instructions {
                        match instruction {
                            crate::bytecode::Instruction::LoadCurrentPackage(package)
                                if *package >= package_count =>
                            {
                                return Err(invalid(format!(
                                    "{role} (function `{}`) loads package {package} of \
                                     {package_count}",
                                    function.name()
                                )));
                            }
                            crate::bytecode::Instruction::VirtualCall {
                                nargs, self_arg, ..
                            } if self_arg >= nargs => {
                                return Err(invalid(format!(
                                    "{role} (function `{}`) dispatches a virtual call on \
                                     argument {self_arg} of {nargs}",
                                    function.name()
                                )));
                            }
                            _ => {}
                        }
                    }
                    if let Some((table, _)) = function
                        .bytecode
                        .switch_tables
                        .iter()
                        .enumerate()
                        .find(|(_, table)| !table.dispatch.is_dispatchable())
                    {
                        return Err(invalid(format!(
                            "{role} (function `{}`) switch table {table} is not solved",
                            function.name()
                        )));
                    }
                }
                Object::Interface(interface) => {
                    if let Some(default) = &interface.structural_default {
                        for (mname, func) in &default.methods {
                            function(
                                *func,
                                &format!("{role} structural default `{mname}`"),
                                false,
                            )?;
                        }
                    }
                    for method in &interface.methods {
                        if let Some(default) = method.default {
                            function(
                                default,
                                &format!("{role} (interface) default of `{}`", method.name),
                                true,
                            )?;
                        }
                    }
                }
                Object::Class(class) => {
                    for (name, method) in &class.methods {
                        function(
                            method.function,
                            &format!("{role} (class) method `{name}`"),
                            false,
                        )?;
                    }
                }
                Object::GenericFunction(generic)
                    if generic.function.raw() >= self.globals.len() =>
                {
                    return Err(invalid(format!(
                        "{role} (generic value) references cell {} of {}",
                        generic.function.raw(),
                        self.globals.len()
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn add_object(&mut self, object: Object) -> usize {
        let idx = self.objects.len();
        self.objects.push(object);
        idx
    }

    pub fn add_global(&mut self, value: ConstValue) {
        self.globals.push(value);
    }

    fn root_viewpoint(&self) -> impl Iterator<Item = (&baml_base::Name, &ProgramPackage)> {
        let root = &self.packages[self.root as usize];
        std::iter::once((&root.name, root)).chain(
            root.edges
                .iter()
                .map(|edge| (&edge.name, &self.packages[edge.target as usize])),
        )
    }

    pub fn rendered_callables(&self) -> HashMap<String, RenderedCallable> {
        let mut out = HashMap::new();
        for (spelling, package) in self.root_viewpoint() {
            for path in package.globals.keys() {
                let name = match path {
                    DeclPath::Function(FnPath::Free(local)) => format!("{spelling}.{local}"),
                    DeclPath::Function(FnPath::Method { class, name }) => {
                        format!("{spelling}.{class}.{name}")
                    }
                    DeclPath::Let(_) | DeclPath::InterfaceBody(_) => continue,
                    DeclPath::Class(_)
                    | DeclPath::Enum(_)
                    | DeclPath::Interface(_)
                    | DeclPath::TypeAlias(_) => unreachable!("a type owns no cell"),
                };
                let slot = package
                    .global_slot(path)
                    .unwrap_or_else(|| unreachable!("the path was read from the slot map"));
                let ConstValue::Object(object) = self.globals[slot.raw()] else {
                    unreachable!("a callable's cell holds its object")
                };
                out.insert(name, RenderedCallable { object, slot });
            }
        }
        out
    }

    pub fn rendered_lets(&self) -> HashMap<String, GlobalIndex> {
        let mut out = HashMap::new();
        for (spelling, package) in self.root_viewpoint() {
            for path in package.globals.keys() {
                if let DeclPath::Let(local) = path {
                    let slot = package
                        .global_slot(path)
                        .unwrap_or_else(|| unreachable!("the path was read from the slot map"));
                    out.insert(format!("{spelling}.{local}"), slot);
                }
            }
        }
        out
    }
}

pub struct HostDeclarationNames<'a> {
    program: &'a Program,
    by_object: HashMap<usize, baml_type::TypeName>,
}

impl HostDeclarationNames<'_> {
    pub fn type_head_name(
        &self,
        head: &crate::TypeHead,
    ) -> Result<baml_type::TypeName, crate::UnnameableHead> {
        let tag = head.tag();
        let index = tag
            .static_index()
            .filter(|index| {
                self.program
                    .objects
                    .get(*index)
                    .and_then(Object::declaration_tag)
                    == Some(tag)
            })
            .ok_or(crate::UnnameableHead(tag))?;
        self.by_object
            .get(&index)
            .cloned()
            .ok_or(crate::UnnameableHead(tag))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderedCallable {
    pub object: ObjectIndex,
    pub slot: GlobalIndex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SysOpErrorCategory {
    Io,
    Timeout,
    InvalidArgument,
    ParseError,
    Unsupported,
    AccessError,
    RenderPrompt,
    LlmClient,
    CompilationError,
    HostCallable,
}

impl std::fmt::Display for SysOpErrorCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io => write!(f, "Io"),
            Self::Timeout => write!(f, "Timeout"),
            Self::InvalidArgument => write!(f, "InvalidArgument"),
            Self::ParseError => write!(f, "ParseError"),
            Self::Unsupported => write!(f, "Unsupported"),
            Self::AccessError => write!(f, "AccessError"),
            Self::RenderPrompt => write!(f, "RenderPrompt"),
            Self::LlmClient => write!(f, "LlmClient"),
            Self::CompilationError => write!(f, "CompilationError"),
            Self::HostCallable => write!(f, "HostCallable"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SysOpPanicCategory {
    HostPanic,
}

impl std::fmt::Display for SysOpPanicCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HostPanic => write!(f, "HostPanic"),
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/sys_op_generated.rs"));

#[cfg(feature = "heap_debug")]
#[derive(Clone, Debug)]
pub enum SentinelKind {
    Uninit,
    TlabCanary {
        chunk_start: usize,
        chunk_end: usize,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BoxedConstant {
    Float(FloatBits),
    Int(i64),
}

impl BoxedConstant {
    fn of(cv: &ConstValue) -> Option<Self> {
        match cv {
            ConstValue::Float(f) if Value::try_inline_float(f.get()).is_none() => {
                Some(Self::Float(*f))
            }
            ConstValue::Int(i) if !Value::fits_inline(*i) => Some(Self::Int(*i)),
            _ => None,
        }
    }

    fn object(self) -> Object {
        match self {
            Self::Float(float) => Object::Float(float.get()),
            Self::Int(i) => Object::Int(i),
        }
    }
}

pub struct BoxedConstants(HashMap<BoxedConstant, usize>);

impl BoxedConstants {
    pub fn index_of(&self, cv: &ConstValue) -> Option<usize> {
        self.0.get(&BoxedConstant::of(cv)?).copied()
    }
}

pub fn box_compile_time_constants(
    compile_time_objects: &mut Vec<Object>,
    globals: &[crate::ConstValue],
) -> BoxedConstants {
    let mut indices: HashMap<BoxedConstant, usize> = HashMap::new();
    let mut order: Vec<BoxedConstant> = Vec::new();
    let base = compile_time_objects.len();
    let function_constants = compile_time_objects.iter().flat_map(|obj| match obj {
        Object::Function(func) => func.bytecode.constants.as_slice(),
        _ => &[],
    });
    for cv in function_constants.chain(globals) {
        if let Some(key) = BoxedConstant::of(cv) {
            indices.entry(key).or_insert_with(|| {
                order.push(key);
                base + order.len() - 1
            });
        }
    }
    compile_time_objects.extend(order.into_iter().map(BoxedConstant::object));
    for obj in compile_time_objects.iter_mut() {
        if let Object::Function(func) = obj {
            for cv in &mut func.bytecode.constants {
                if let Some(&idx) = BoxedConstant::of(cv).and_then(|key| indices.get(&key)) {
                    *cv = ConstValue::Object(crate::indexable::ObjectIndex::from_raw(idx));
                }
            }
        }
    }
    BoxedConstants(indices)
}

pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_string();
    }
    if f.is_infinite() {
        return if f.is_sign_positive() {
            "Infinity".to_string()
        } else {
            "-Infinity".to_string()
        };
    }
    let s = f.to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

include!(concat!(env!("OUT_DIR"), "/errors_generated.rs"));
include!(concat!(env!("OUT_DIR"), "/panics_generated.rs"));

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Cell {
    pub value: AtomicValueSlot,
}

impl Cell {
    pub fn new(value: Value) -> Self {
        Self {
            value: AtomicValueSlot::new(value),
        }
    }

    #[inline]
    pub fn load(&self) -> Value {
        self.value.load()
    }

    #[inline]
    pub fn store(&self, value: Value) {
        self.value.store(value);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Type {
    OmittedArg,
    Int,
    Float,
    Bool,
    Object(ObjectType),
}

impl std::fmt::Display for Type {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Type::OmittedArg => write!(f, "omitted argument"),
            Type::Int => write!(f, "int"),
            Type::Float => write!(f, "float"),
            Type::Bool => write!(f, "bool"),
            Type::Object(object_type) => write!(f, "{object_type}"),
        }
    }
}

impl<O: Into<ObjectType>> From<O> for Type {
    fn from(obj: O) -> Self {
        Type::Object(obj.into())
    }
}

impl Type {
    pub fn of(value: &Value, when_object: impl FnOnce(HeapPtr) -> ObjectType) -> Self {
        match value.kind() {
            ValueKind::OmittedArg => Type::OmittedArg,
            ValueKind::Int(_) => Type::Int,
            ValueKind::Bool(_) => Type::Bool,
            ValueKind::Float(_) => Type::Float,
            ValueKind::Object(ptr) => match when_object(ptr) {
                ObjectType::Float => Type::Float,
                ObjectType::Int => Type::Int,
                other => Type::Object(other),
            },
            ValueKind::Null => Type::Object(ObjectType::Any),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConstValue, Program, Type, Value, format_float};

    #[test]
    fn compiled_head_names_require_a_matching_named_declaration() {
        use baml_base::Name;
        use baml_type::{TypeName, typetag::TypeTag};

        use crate::{
            Enum, Object, TypeHead,
            types::{LocalName, Owner, ProgramPackage},
        };

        let mut program = Program::default();
        program.packages.push(ProgramPackage {
            name: Name::new("user"),
            ..ProgramPackage::default()
        });
        let tag = TypeTag::of_static_index(0);
        let head = TypeHead::unresolved(tag);
        assert!(
            program
                .host_declaration_names()
                .type_head_name(&head)
                .is_err()
        );

        program
            .objects
            .push(Object::String("not a declaration".into()));
        assert!(
            program
                .host_declaration_names()
                .type_head_name(&head)
                .is_err()
        );

        let path = LocalName::new(Vec::new(), Name::new("Status"));
        program.objects[crate::ObjectIndex::from_raw(0)] = Object::Enum(Box::new(Enum {
            path: path.clone(),
            type_tag: TypeTag::of_static_index(1),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::new(),
            owner: Owner::anonymous(),
            telemetry_definition: crate::DefinitionCell::default(),
            shared_variants: Box::default(),
        }));
        assert!(
            program
                .host_declaration_names()
                .type_head_name(&head)
                .is_err()
        );

        program.objects[crate::ObjectIndex::from_raw(0)].assign_declaration_tag(tag);
        assert!(
            program
                .host_declaration_names()
                .type_head_name(&head)
                .is_err()
        );
        program.packages[0]
            .enums
            .insert(path, crate::ObjectIndex::from_raw(0));
        assert_eq!(
            program.host_declaration_names().type_head_name(&head),
            Ok(TypeName::from_dotted_path("user.Status"))
        );
        assert!(!head.is_resolved());
        assert!(head.to_name().is_err());

        program.packages[0].enums.clear();
        let names = program.host_declaration_names();
        assert!(names.type_head_name(&head).is_err());
        assert!(
            names
                .type_head_name(&TypeHead::unresolved(TypeTag::fresh_dynamic()))
                .is_err()
        );
    }

    #[test]
    fn an_empty_program_is_refused_for_its_root() {
        let error = Program::default()
            .validate()
            .expect_err("no package for the root");
        assert!(error.0.contains("the root is package 0 of 0"), "{error}");
    }

    #[test]
    fn test_format_float() {
        assert_eq!(format_float(0.0), "0.0");
        assert_eq!(format_float(1.0), "1.0");
        assert_eq!(format_float(-1.0), "-1.0");
        assert_eq!(format_float(100.0), "100.0");
        assert_eq!(format_float(999_999_999_999_999.0), "999999999999999.0");

        assert_eq!(format_float(2.5), "2.5");
        assert_eq!(format_float(0.1), "0.1");
        assert_eq!(format_float(-0.001), "-0.001");

        assert_eq!(format_float(f64::INFINITY), "Infinity");
        assert_eq!(format_float(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(format_float(f64::NAN), "NaN");
    }

    #[test]
    fn omitted_arg_roundtrip_stays_in_sync() {
        let value = ConstValue::OmittedArg.to_value(|_| unreachable!("no object expected"));

        assert_eq!(value, Value::OMITTED_ARG);
        assert_eq!(
            Type::of(&value, |_| unreachable!("omitted arg is not an object")),
            Type::OmittedArg
        );
        assert_eq!(value.to_string(), "<omitted>");
    }
}
