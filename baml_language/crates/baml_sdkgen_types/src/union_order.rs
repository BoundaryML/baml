//! Rule 9: the numbers of a union's members on the wire. The library
//! numbers the members of a union of two or more in one canonical order
//! that depends only on the member types (`bex2_boundary` README, "Union
//! member numbers"); a generator that fixes member numbers when its code is
//! generated computes the same order here, from the symbol pool, and runs
//! the library's own cases (`bex2_boundary/tests/fixtures/union_order.json`).
//!
//! The order compares two member types as `describe` writes them (a
//! recursive alias as its body, its self-reference `unknown`): first by
//! kind, in the order `null`, `bool`, `int`, `float`, `string`, `bytes`,
//! `bigint`, `literal`, `enum`, `class`, `interface`, `host_value`, `list`,
//! `map`, `tuple`, `optional`, `union`, `function`, `future`, `unknown`,
//! `never`, `type`, `erased`; then by their parts (see [`Describe`]).

use std::cmp::Ordering;

use baml_base::Literal;

use crate::{ClassCrossing, Name, Symbol, SymbolPool, Ty, UnionNamer, UnionShape};

/// A member type as `describe` writes it, ordered as the library orders
/// union members: the variant order is the kind order, and each variant's
/// fields are its parts in the order they are compared (a count before a
/// list, so fewer items sort first).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Describe {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Bigint,
    /// A literal: by sort (bool, int, float, string, bigint), then value.
    Literal(LiteralKey),
    /// An enum by qualified name; the whole enum (`None`) before any of its
    /// variants, variants by index.
    Enum(String, Option<u32>),
    /// A class by qualified name, then the number of type arguments, then
    /// the arguments.
    Class(String, usize, Vec<Describe>),
    Interface(String),
    HostValue,
    List(Box<Describe>),
    Map(Box<Describe>, Box<Describe>),
    Tuple(usize, Vec<Describe>),
    Optional(Box<Describe>),
    /// A union inside a member: the number of members, then the members in
    /// their own canonical order.
    Union(usize, Vec<Describe>),
    /// The number of parameters, the parameters, the result, the thrown
    /// type.
    Function(usize, Vec<Describe>, Box<Describe>, Box<Describe>),
    Future(Box<Describe>, Box<Describe>),
    Unknown,
    Never,
    Type,
    /// A type parameter (`Some(index)`), or a resource or prompt type
    /// (`None`, first).
    Erased(Option<u32>),
}

/// A literal's place in the order: its sort, then its value.
#[derive(Clone, Debug, PartialEq)]
pub struct LiteralKey(pub Literal);

impl LiteralKey {
    fn sort(&self) -> u8 {
        match &self.0 {
            Literal::Bool(_) => 0,
            Literal::Int(_) => 1,
            Literal::Float(_) => 2,
            Literal::String(_) => 3,
            Literal::Bigint(_) => 4,
        }
    }
}

impl Eq for LiteralKey {}

impl PartialOrd for LiteralKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for LiteralKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort()
            .cmp(&other.sort())
            .then_with(|| match (&self.0, &other.0) {
                (Literal::Bool(a), Literal::Bool(b)) => a.cmp(b),
                (Literal::Int(a), Literal::Int(b)) => a.cmp(b),
                (Literal::Float(a), Literal::Float(b)) => {
                    let (a, b) = (
                        a.parse::<f64>().unwrap_or(f64::NAN),
                        b.parse::<f64>().unwrap_or(f64::NAN),
                    );
                    a.total_cmp(&b)
                }
                (Literal::String(a), Literal::String(b)) => a.as_bytes().cmp(b.as_bytes()),
                (Literal::Bigint(a), Literal::Bigint(b)) => a.cmp(b),
                _ => Ordering::Equal,
            })
    }
}

impl UnionNamer<'_> {
    /// The member numbers of a flat union (rule 9): `numbers[i]` is the
    /// number on the wire of `shape.members[i]`, its place in the canonical
    /// order. `expanding` is the recursive alias whose body the union is,
    /// when it is one: its references to itself are `unknown` there, as the
    /// library describes them.
    pub fn member_numbers(&self, shape: &UnionShape, expanding: Option<&Name>) -> Vec<u32> {
        let members: Vec<&Ty> = shape.members.iter().map(|m| &m.canonical).collect();
        let order = self.canonical_order(&members, expanding);
        let mut numbers = vec![0u32; members.len()];
        for (number, &index) in order.iter().enumerate() {
            numbers[index] = u32::try_from(number).expect("a union has fewer than 2^32 members");
        }
        numbers
    }

    /// The indexes of `members` in the canonical order.
    pub fn canonical_order(&self, members: &[&Ty], expanding: Option<&Name>) -> Vec<usize> {
        let mut stack: Vec<Name> = expanding.into_iter().cloned().collect();
        let keys: Vec<Describe> = members
            .iter()
            .map(|member| self.describe(&self.canonical(member), &mut stack))
            .collect();
        let mut order: Vec<usize> = (0..members.len()).collect();
        order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
        order
    }

    /// A canonical member type as `describe` writes it. `expanding` holds
    /// the recursive aliases being unrolled: a reference to one of them is
    /// `unknown`.
    pub fn describe(&self, ty: &Ty, expanding: &mut Vec<Name>) -> Describe {
        let boxed = |d: Describe| Box::new(d);
        match ty {
            Ty::Null => Describe::Null,
            Ty::Bool => Describe::Bool,
            Ty::Int => Describe::Int,
            Ty::Float => Describe::Float,
            Ty::String => Describe::String,
            Ty::Uint8Array => Describe::Bytes,
            Ty::Bigint => Describe::Bigint,
            Ty::Literal(value, _) => Describe::Literal(LiteralKey(value.clone())),
            Ty::Enum(name) => Describe::Enum(qualified(name), None),
            Ty::EnumVariant(name, variant) => {
                let index = match self.pool().get(name) {
                    Some(Symbol::Enum(en)) => en
                        .variants
                        .iter()
                        .position(|v| v.name == *variant)
                        .and_then(|i| u32::try_from(i).ok()),
                    _ => None,
                };
                Describe::Enum(qualified(name), index)
            }
            Ty::Class(name, args) => {
                if is_host_value(name, self.pool()) {
                    return Describe::HostValue;
                }
                let args: Vec<Describe> =
                    args.iter().map(|a| self.describe(a, expanding)).collect();
                Describe::Class(qualified(name), args.len(), args)
            }
            Ty::Media(kind) => match kind {
                baml_base::MediaKind::Generic => Describe::Interface("baml.media.Media".to_owned()),
                kind => Describe::Class(format!("baml.media.{kind:?}"), 0, Vec::new()),
            },
            Ty::Interface(name, ..) => Describe::Interface(qualified(name)),
            Ty::List(inner) => Describe::List(boxed(self.describe(inner, expanding))),
            Ty::Map { key, value } => Describe::Map(
                boxed(self.describe(key, expanding)),
                boxed(self.describe(value, expanding)),
            ),
            Ty::Tuple(items) => {
                let items: Vec<Describe> =
                    items.iter().map(|i| self.describe(i, expanding)).collect();
                Describe::Tuple(items.len(), items)
            }
            Ty::Union(items) => {
                // Flat and canonical already: `null` makes it an optional of
                // the rest.
                let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
                let rest = match non_null.as_slice() {
                    [] => Describe::Null,
                    [only] => self.describe(only, expanding),
                    members => {
                        let mut keys: Vec<Describe> = members
                            .iter()
                            .map(|m| self.describe(m, expanding))
                            .collect();
                        keys.sort();
                        Describe::Union(keys.len(), keys)
                    }
                };
                if non_null.len() == items.len() {
                    rest
                } else {
                    Describe::Optional(boxed(rest))
                }
            }
            Ty::Function {
                params,
                ret,
                throws,
            } => {
                let params: Vec<Describe> = params
                    .iter()
                    .map(|p| self.describe(&p.ty, expanding))
                    .collect();
                Describe::Function(
                    params.len(),
                    params,
                    boxed(self.describe(ret, expanding)),
                    boxed(self.describe(throws, expanding)),
                )
            }
            Ty::Future(value, error) => Describe::Future(
                boxed(self.describe(value, expanding)),
                boxed(self.describe(error, expanding)),
            ),
            Ty::TypeAlias(name) => {
                if expanding.contains(name) {
                    return Describe::Unknown;
                }
                match self.pool().get(name) {
                    Some(Symbol::TypeAlias(alias)) => {
                        expanding.push(name.clone());
                        let body = self.canonical(&alias.resolves_to);
                        let described = self.describe(&body, expanding);
                        expanding.pop();
                        described
                    }
                    _ => Describe::Unknown,
                }
            }
            Ty::Unknown | Ty::AssociatedTypeProjection { .. } => Describe::Unknown,
            Ty::Never => Describe::Never,
            Ty::Type => Describe::Type,
            Ty::TypeVar(param) => Describe::Erased(Some(param.index())),
            Ty::Resource | Ty::PromptAst => Describe::Erased(None),
        }
    }
}

/// The qualified name `describe` gives a type: without the root package
/// (`ns.Name`), with any other package (`baml.time.Duration`).
fn qualified(name: &Name) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !name.is_local() {
        parts.push(name.package().as_str().to_owned());
    }
    parts.extend(name.namespace().iter().map(|n| n.as_str().to_owned()));
    parts.push(name.name().as_str().to_owned());
    parts.join(".")
}

/// Whether the class `name` is a host's own value (`baml.host.Value`),
/// which `describe` writes as `host_value`.
fn is_host_value(name: &Name, pool: &SymbolPool) -> bool {
    match pool.get(name) {
        Some(Symbol::Class(class)) => class.crossing == ClassCrossing::HostValue,
        _ => qualified(name) == "baml.host.Value",
    }
}

#[cfg(test)]
#[path = "union_order_tests.rs"]
mod tests;
