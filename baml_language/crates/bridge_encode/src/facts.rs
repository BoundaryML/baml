use std::collections::{HashMap, HashSet};

use baml_sdkgen_types::ProgramDescriptor;
use baml_type::{Name, ParamTy, RuntimeTy, WireHead};

use crate::{
    error::FactsError,
    host::{Head, SlotTy},
};

#[derive(Debug, Default)]
pub struct Facts {
    functions: HashMap<String, FunctionSig>,
    classes: HashMap<Head, ClassFacts>,
    enums: HashMap<Head, EnumFacts>,
    recursive: HashMap<Head, SlotTy>,
    expanded: HashMap<Head, SlotTy>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSig {
    pub class_generic_params: Vec<Name>,
    pub generic_params: Vec<Name>,
    pub params: Vec<Param>,
    pub ret: SlotTy,
    pub throws: SlotTy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub ty: SlotTy,
    pub has_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassFacts {
    pub name: Head,
    pub generic_params: Vec<Name>,
    pub fields: Vec<(String, SlotTy)>,
    pub crossing: baml_type::ClassCrossing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumFacts {
    pub name: Head,
    pub variants: Vec<String>,
}

impl Facts {
    pub fn from_descriptor(descriptor: &ProgramDescriptor) -> Result<Self, FactsError> {
        let raw: HashMap<Head, (RuntimeTy, bool)> = descriptor
            .type_aliases
            .iter()
            .map(|alias| {
                (
                    alias.name.clone(),
                    (RuntimeTy::from(&alias.resolves_to), alias.recursive),
                )
            })
            .collect();
        let state = |ty: RuntimeTy| {
            stated(ty, &raw, &mut Vec::new())
                .map(|ty| ty.map_heads(&mut |name: &Head| WireHead::Static(name.clone())))
        };
        let mut facts = Facts::default();
        for function in &descriptor.functions {
            let params = function
                .params
                .iter()
                .map(|param| {
                    Ok(Param {
                        name: param.name.as_str().to_string(),
                        ty: state(RuntimeTy::from(&param.ty))?,
                        has_default: param.has_default,
                    })
                })
                .collect::<Result<_, FactsError>>()?;
            facts.functions.insert(
                function.fqn.clone(),
                FunctionSig {
                    class_generic_params: function.class_generic_params.clone(),
                    generic_params: function.generic_params.clone(),
                    params,
                    ret: state(RuntimeTy::from(&function.ret))?,
                    throws: state(RuntimeTy::from(&function.throws))?,
                },
            );
        }
        for class in &descriptor.classes {
            let fields = class
                .fields
                .iter()
                .map(|field| {
                    Ok((
                        field.name.as_str().to_string(),
                        state(RuntimeTy::from(&field.ty))?,
                    ))
                })
                .collect::<Result<_, FactsError>>()?;
            facts.classes.insert(
                class.name.clone(),
                ClassFacts {
                    name: class.name.clone(),
                    generic_params: class.generic_params.clone(),
                    fields,
                    crossing: class.crossing,
                },
            );
        }
        for enumeration in &descriptor.enums {
            facts.enums.insert(
                enumeration.name.clone(),
                EnumFacts {
                    name: enumeration.name.clone(),
                    variants: enumeration
                        .variants
                        .iter()
                        .map(|variant| variant.as_str().to_string())
                        .collect(),
                },
            );
        }
        for (name, (body, recursive)) in &raw {
            let body = state(body.clone())?;
            if *recursive {
                facts.recursive.insert(name.clone(), body);
            } else {
                facts.expanded.insert(name.clone(), body);
            }
        }
        Ok(facts)
    }

    pub fn stated_form(&self, ty: SlotTy) -> SlotTy {
        match ty {
            SlotTy::TypeAlias(WireHead::Static(name)) if !self.recursive.contains_key(&name) => {
                match self.expanded.get(&name) {
                    Some(body) => body.clone(),
                    None => SlotTy::TypeAlias(WireHead::Static(name)),
                }
            }
            SlotTy::Union(members) => {
                let mut out: Vec<SlotTy> = Vec::with_capacity(members.len());
                for member in &members {
                    match self.stated_form(member.clone()) {
                        SlotTy::Union(nested) => {
                            for member in &nested {
                                push_distinct(&mut out, member.clone());
                            }
                        }
                        member => push_distinct(&mut out, member),
                    }
                }
                union_of(out)
            }
            other => other.map_children(&mut |child| self.stated_form(child.clone())),
        }
    }

    pub fn function(&self, fqn: &str) -> Option<&FunctionSig> {
        self.functions.get(fqn)
    }

    pub fn class(&self, name: &Head) -> Option<&ClassFacts> {
        self.classes.get(name)
    }

    pub fn enumeration(&self, name: &Head) -> Option<&EnumFacts> {
        self.enums.get(name)
    }

    pub(crate) fn unfold<'a>(&'a self, mut ty: &'a SlotTy) -> &'a SlotTy {
        let mut seen: Vec<&Head> = Vec::new();
        while let SlotTy::TypeAlias(WireHead::Static(name)) = ty {
            if seen.contains(&name) {
                break;
            }
            seen.push(name);
            match self.recursive.get(name) {
                Some(body) => ty = body,
                None => break,
            }
        }
        ty
    }

    pub(crate) fn flatten<'a>(&'a self, members: &'a [SlotTy]) -> Vec<&'a SlotTy> {
        let mut out = Vec::with_capacity(members.len());
        let mut seen = HashSet::new();
        self.flatten_into(members, &mut seen, &mut out);
        out
    }

    fn flatten_into<'a>(
        &'a self,
        members: &'a [SlotTy],
        seen: &mut HashSet<&'a Head>,
        out: &mut Vec<&'a SlotTy>,
    ) {
        for member in members {
            match member {
                SlotTy::TypeAlias(WireHead::Static(name)) => {
                    if !seen.insert(name) {
                        continue;
                    }
                    match self.recursive.get(name) {
                        Some(SlotTy::Union(nested)) => self.flatten_into(nested, seen, out),
                        Some(body) => {
                            if !out.contains(&body) {
                                out.push(body);
                            }
                        }
                        None => {
                            if !out.contains(&member) {
                                out.push(member);
                            }
                        }
                    }
                    seen.remove(name);
                }
                SlotTy::Union(nested) => self.flatten_into(nested, seen, out),
                other => {
                    if !out.contains(&other) {
                        out.push(other);
                    }
                }
            }
        }
    }
}

fn stated(
    ty: RuntimeTy,
    aliases: &HashMap<Head, (RuntimeTy, bool)>,
    path: &mut Vec<Head>,
) -> Result<RuntimeTy, FactsError> {
    match ty {
        RuntimeTy::TypeAlias(name) => match aliases.get(&name) {
            Some((_, true)) => Ok(RuntimeTy::TypeAlias(name)),
            Some((body, false)) => {
                if path.contains(&name) {
                    return Err(FactsError::AliasCycle(name));
                }
                path.push(name.clone());
                let body = stated(body.clone(), aliases, path)?;
                path.pop();
                Ok(body)
            }
            None => Err(FactsError::UnknownAlias(name)),
        },
        RuntimeTy::Union(members) => {
            let mut out: Vec<RuntimeTy> = Vec::with_capacity(members.len());
            for member in &members {
                match stated(member.clone(), aliases, path)? {
                    RuntimeTy::Union(nested) => {
                        for member in &nested {
                            push_distinct(&mut out, member.clone());
                        }
                    }
                    member => push_distinct(&mut out, member),
                }
            }
            Ok(union_of(out))
        }
        other => {
            let mut failure = None;
            let mapped =
                other.map_children(&mut |child| match stated(child.clone(), aliases, path) {
                    Ok(child) => child,
                    Err(error) => {
                        failure.get_or_insert(error);
                        child.clone()
                    }
                });
            match failure {
                Some(error) => Err(error),
                None => Ok(mapped),
            }
        }
    }
}

fn push_distinct<N: Clone + PartialEq>(members: &mut Vec<RuntimeTy<N>>, member: RuntimeTy<N>) {
    if !members.contains(&member) {
        members.push(member);
    }
}

fn union_of<N: Clone>(mut members: Vec<RuntimeTy<N>>) -> RuntimeTy<N> {
    match members.len() {
        1 => members.pop().expect("one member"),
        _ => RuntimeTy::Union(members.into()),
    }
}

pub(crate) fn substitute<N: Clone>(
    ty: &RuntimeTy<N>,
    resolve: &impl Fn(&ParamTy) -> Option<RuntimeTy<N>>,
) -> RuntimeTy<N> {
    match ty {
        RuntimeTy::TypeVar(param) => resolve(param).unwrap_or_else(|| ty.clone()),
        other => other.map_children(&mut |child| substitute(child, resolve)),
    }
}

pub(crate) fn mentions_type_var<N: Clone>(ty: &RuntimeTy<N>) -> bool {
    if matches!(ty, RuntimeTy::TypeVar(_)) {
        return true;
    }
    let mut found = false;
    ty.visit_children(&mut |child| found = found || mentions_type_var(child));
    found
}

pub(crate) fn first_type_var<N: Clone>(ty: &RuntimeTy<N>) -> Option<ParamTy> {
    if let RuntimeTy::TypeVar(param) = ty {
        return Some(param.clone());
    }
    let mut found = None;
    ty.visit_children(&mut |child| {
        if found.is_none() {
            found = first_type_var(child);
        }
    });
    found
}
