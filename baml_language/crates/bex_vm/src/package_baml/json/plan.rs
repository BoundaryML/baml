use std::sync::{Arc, OnceLock};

use bex_vm_types::{HeapPtr, Object, RealizedTy, RootHaver, RootVisitor, TypeHead};
use rustc_hash::FxHashMap;
use sys_types::JsonNaming;

use crate::BexVm;

#[derive(Clone)]
pub(super) struct ClassPlan {
    pub(super) head: TypeHead,
    pub(super) class: HeapPtr,
    pub(super) type_args: Box<[RealizedTy]>,
    pub(super) fields: Vec<FieldPlan>,
    pub(super) shared_keys: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Rest {
    Unclaimed,
    Whole,
}

#[derive(Clone)]
pub(super) struct FieldPlan {
    pub(super) key: String,
    hash: OnceLock<u64>,
    pub(super) shown: bool,
    pub(super) rest: Option<Rest>,
    pub(super) ty: RealizedTy,
    pub(super) may_be_absent: bool,
}

impl FieldPlan {
    pub(super) fn hash(&self) -> u64 {
        *self
            .hash
            .get_or_init(|| bex_vm_types::map_string_hash(&self.key))
    }
}

impl ClassPlan {
    pub(super) fn named(&self) -> String {
        baml_type::HeadDisplay::head_display_name(&self.head)
    }

    pub(super) fn field_name(&self, vm: &BexVm, index: usize) -> String {
        match vm.get_object(self.class) {
            Object::Class(class) => class.instance_fields()[index].name.clone(),
            _ => self.fields[index].key.clone(),
        }
    }

    fn new(
        vm: &BexVm,
        head: TypeHead,
        type_args: &[RealizedTy],
        naming: JsonNaming,
    ) -> Result<Self, String> {
        let class = head.ptr();
        let Object::Class(declaration) = vm.get_object(class) else {
            return Err(baml_type::HeadDisplay::head_display_name(&head));
        };
        let Ok(declared) = declaration.buildable_fields() else {
            return Err(baml_type::HeadDisplay::head_display_name(&head));
        };
        let fallback = declared.iter().any(|field| field.json_fallback);
        let fields: Vec<FieldPlan> = declared
            .iter()
            .map(|field| {
                let ty = vm.realize_field_ty(&field.field_template, type_args);
                let key = naming
                    .key(
                        &field.name,
                        field.alias.as_deref(),
                        field.json_rename.as_deref(),
                    )
                    .to_owned();
                FieldPlan {
                    hash: OnceLock::new(),
                    key,
                    shown: naming.shows(field.skip) && !field.json_flatten && !fallback,
                    rest: if field.json_fallback {
                        Some(Rest::Whole)
                    } else {
                        field.json_flatten.then_some(Rest::Unclaimed)
                    },
                    may_be_absent: baml_type::accepts_null::accepts_null(ty.as_ty(), &|head| {
                        baml_type::normalize::TypeContext::alias_def(vm, head)
                    }),
                    ty,
                }
            })
            .collect();
        let shown: Vec<&str> = fields
            .iter()
            .filter(|field| field.shown)
            .map(|field| field.key.as_str())
            .collect();
        let shared_keys = shown
            .iter()
            .enumerate()
            .any(|(i, key)| shown[..i].contains(key));
        Ok(Self {
            head,
            class,
            type_args: type_args.into(),
            fields,
            shared_keys,
        })
    }

    pub(super) fn is_fallback(&self) -> bool {
        self.fields
            .iter()
            .any(|field| field.rest == Some(Rest::Whole))
    }

    pub(super) fn reads_rest(&self) -> bool {
        self.fields.iter().any(|field| field.rest.is_some())
    }

    pub(super) fn fields_named<'a>(&'a self, key: &'a str) -> impl Iterator<Item = usize> + 'a {
        let mut found = false;
        self.fields
            .iter()
            .enumerate()
            .filter(move |(_, field)| {
                if found && !self.shared_keys {
                    return false;
                }
                let hit = field.shown && field.key == key;
                found |= hit;
                hit
            })
            .map(|(i, _)| i)
    }
}

impl RootHaver for ClassPlan {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            head,
            class,
            type_args,
            fields,
            shared_keys: _,
        } = self;
        head.visit_roots(visitor);
        class.visit_roots(visitor);
        type_args.visit_roots(visitor);
        for FieldPlan {
            key: _,
            hash: _,
            shown: _,
            rest: _,
            ty,
            may_be_absent: _,
        } in fields
        {
            ty.visit_roots(visitor);
        }
    }
}

pub(super) struct Plans {
    pub(super) naming: JsonNaming,
    classes: FxHashMap<(TypeHead, Box<[RealizedTy]>), Arc<ClassPlan>>,
    pub(super) unions: FxHashMap<Box<[RealizedTy]>, Option<Arc<super::union::UnionTags>>>,
    pub(super) impossible: FxHashMap<Box<[RealizedTy]>, Impossible>,
}

pub(super) type Impossible = Arc<[(usize, String)]>;

impl Plans {
    pub(super) fn new(naming: JsonNaming) -> Self {
        Self {
            naming,
            classes: FxHashMap::default(),
            unions: FxHashMap::default(),
            impossible: FxHashMap::default(),
        }
    }

    pub(super) fn class(
        &mut self,
        vm: &BexVm,
        head: TypeHead,
        type_args: &[RealizedTy],
    ) -> Result<Arc<ClassPlan>, String> {
        if let Some(plan) = self.classes.get(&(head, type_args.into())) {
            return Ok(Arc::clone(plan));
        }
        let plan = Arc::new(ClassPlan::new(vm, head, type_args, self.naming)?);
        self.classes
            .insert((head, type_args.into()), Arc::clone(&plan));
        Ok(plan)
    }

    pub(super) fn len(&self) -> usize {
        self.classes.len() + self.unions.len() + self.impossible.len()
    }
}
