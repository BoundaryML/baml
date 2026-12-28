//! How a union is named in generated code for a target with nominal types
//! (Go, Rust, and any later one): rules 1 to 4 of the union naming decision.
//!
//! 1. **One type per distinct union.** A union is its flat set of members:
//!    nested unions and aliases are spliced, duplicates dropped, `null` taken
//!    out (a nullable union is an optional of the union of the rest).
//! 2. **The name comes only from the members**, never from which aliases
//!    exist: each member gives one component; the components are sorted
//!    alphabetically and joined with `Or` (`BoolOrString`).
//! 3. **Components**: a primitive is its kind (`Int`); a class or enum its
//!    BAML name, with namespace segments (as `PascalCase` words) added one at
//!    a time only while two members share the short name; a list, map, tuple, optional, function or future is
//!    built from its parts (`IntList`, `StringToIntMap`, `IntStringTuple`,
//!    `OptionalInt`, `IntToStringFunction`, `IntFuture`); a literal is its
//!    value (`"active"` → `Active`, `true` → `True`, `1` → `Int1`, `-1` →
//!    `IntNeg1`), with its kind added only when the bare value is not a name
//!    or two members collide, and a hash as the last resort; a type parameter
//!    is its name; a reference to a recursive alias is the alias's name (the
//!    only place an alias names anything: it is what breaks the cycle).
//! 4. **Long unions**: up to 5 members, every component; more, the first
//!    three then `Or<N>More` (`BoolOrFloatOrIntOr9More`). Two different
//!    unions of one scope that get the same name are told apart by a numeric
//!    suffix on the later one in the order of their full component lists.
//!
//! Names and components are [`Words`]: each language puts them in its own
//! casing ([`Words::pascal`] for Go and Rust types).

use std::collections::{BTreeMap, HashMap, HashSet};

use baml_base::Literal;
use sha2::{Digest, Sha256};

use crate::{Freshness, Name, Symbol, SymbolPool, Ty, namespace_segments};

/// Up to this many members, a union's name lists every component.
pub const MAX_NAMED_MEMBERS: usize = 5;
/// A longer union's name lists this many components, then `Or<N>More`.
pub const NAMED_MEMBERS_OF_A_LONG_UNION: usize = 3;
/// A string literal whose name would be longer than this is hashed.
const MAX_LITERAL_NAME_LEN: usize = 30;

/// A name or a component as words, each written as it starts a word in
/// `PascalCase` (`["String", "To", "Int", "Map"]`, `["Int", "Neg", "1"]`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Words(pub Vec<String>);

impl Words {
    /// The words in `PascalCase`: the form Go and Rust give a type.
    pub fn pascal(&self) -> String {
        self.0.iter().map(|word| capitalize(word)).collect()
    }

    fn push(&mut self, word: impl Into<String>) {
        self.0.push(word.into());
    }

    fn extend(&mut self, other: Words) {
        self.0.extend(other.0);
    }
}

impl std::fmt::Display for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.pascal())
    }
}

/// One member of a flat union.
#[derive(Clone, Debug, PartialEq)]
pub struct UnionMember {
    /// The member as written at its first occurrence (aliases at the top
    /// level of the union already spliced; inside the member kept as
    /// written).
    pub ty: Ty,
    /// The member with every non-recursive alias expanded, nested unions
    /// flattened and sorted, and literals normalized: two members are the
    /// same member exactly when these are equal.
    pub canonical: Ty,
    /// The member's component in this union's name (rule 3), told apart
    /// from the other members' components (two components that print the
    /// same in `PascalCase` collide).
    pub component: Words,
}

/// A union as rule 1 sees it: its flat members, sorted by component.
#[derive(Clone, Debug, PartialEq)]
pub struct UnionShape {
    pub members: Vec<UnionMember>,
    /// Whether `null` was a member: the type is then an optional of the
    /// union of the other members.
    pub nullable: bool,
}

impl UnionShape {
    /// The identity of the union: equal for two unions exactly when they
    /// are the same BAML type (whatever order and aliases they were written
    /// with). `null` is not part of it.
    pub fn key(&self) -> String {
        self.members
            .iter()
            .map(|member| {
                let s = member.canonical.to_string();
                format!("{}:{s}", s.len())
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    /// The name by rules 2 and 4, before a scope tells apart two unions
    /// that get the same one ([`name_unions`]).
    pub fn name(&self) -> Words {
        let components: Vec<&Words> = self.members.iter().map(|m| &m.component).collect();
        join_components(&components)
    }

    /// Every component in full, the order [`name_unions`] breaks ties by.
    pub fn full_name(&self) -> String {
        self.members
            .iter()
            .map(|member| member.component.pascal())
            .collect::<Vec<_>>()
            .join("Or")
    }
}

/// The names for the unions of one scope (a package or module), in the
/// order given: the same union always gets the same name; two different
/// unions that would get the same name are told apart by a numeric suffix
/// (`2`, `3`, ...) on the later ones in the order of their full component
/// lists (rule 4).
pub fn name_unions(shapes: &[UnionShape]) -> Vec<Words> {
    // Distinct unions, by key, in the order of their full component lists.
    let mut distinct: BTreeMap<String, &UnionShape> = BTreeMap::new();
    for shape in shapes {
        distinct.entry(shape.key()).or_insert(shape);
    }
    let mut ordered: Vec<(&String, &UnionShape)> = distinct.iter().map(|(k, s)| (k, *s)).collect();
    ordered.sort_by(|(ka, a), (kb, b)| a.full_name().cmp(&b.full_name()).then(ka.cmp(kb)));
    let mut used: HashSet<String> = HashSet::new();
    let mut by_key: HashMap<&String, Words> = HashMap::new();
    for (key, shape) in ordered {
        let base = shape.name();
        let mut candidate = base.clone();
        let mut suffix = 2usize;
        while !used.insert(candidate.pascal()) {
            candidate = base.clone();
            candidate.push(suffix.to_string());
            suffix += 1;
        }
        by_key.insert(key, candidate);
    }
    shapes
        .iter()
        .map(|shape| by_key[&shape.key()].clone())
        .collect()
}

/// Rules 1 to 3 over one symbol pool.
pub struct UnionNamer<'p> {
    pool: &'p SymbolPool,
}

impl<'p> UnionNamer<'p> {
    pub fn new(pool: &'p SymbolPool) -> Self {
        Self { pool }
    }

    /// The symbol pool the names come from.
    pub fn pool(&self) -> &'p SymbolPool {
        self.pool
    }

    /// Whether `name` is a recursive alias (one whose body reaches itself).
    /// Its references are never expanded: such an alias is a type of its
    /// own, named by the alias.
    pub fn is_recursive_alias(&self, name: &Name) -> bool {
        matches!(self.pool.get(name), Some(Symbol::TypeAlias(alias)) if alias.recursive)
    }

    /// The flat union `ty` denotes (rule 1), with each member's component
    /// (rule 3). A type that is not a union is a union of one member.
    pub fn shape(&self, ty: &Ty) -> UnionShape {
        let mut written = Vec::new();
        let mut nullable = false;
        self.splice(ty, &mut written, &mut nullable, &mut Vec::new(), true);
        let mut members: Vec<(Ty, Ty)> = Vec::new();
        for member in written {
            let canonical = self.canonical(&member);
            if !members.iter().any(|(_, c)| *c == canonical) {
                members.push((member, canonical));
            }
        }
        let canonicals: Vec<Ty> = members.iter().map(|(_, c)| c.clone()).collect();
        let components = self.components(&canonicals);
        let mut members: Vec<UnionMember> = members
            .into_iter()
            .zip(components)
            .map(|((ty, canonical), component)| UnionMember {
                ty,
                canonical,
                component,
            })
            .collect();
        members.sort_by(|a, b| {
            a.component
                .pascal()
                .cmp(&b.component.pascal())
                .then_with(|| a.canonical.to_string().cmp(&b.canonical.to_string()))
        });
        UnionShape { members, nullable }
    }

    /// The flat members of `ty` in the order they are written: aliases and
    /// nested unions spliced in place, a repeated member kept at its first
    /// place, `null` left out; each member canonical (as
    /// [`UnionMember::canonical`]). Member numbers follow the members' own
    /// order, but a value that fits several members is matched to the
    /// first of them in this order (rule 9).
    pub fn written_order(&self, ty: &Ty) -> Vec<Ty> {
        let mut written = Vec::new();
        let mut nullable = false;
        self.splice(ty, &mut written, &mut nullable, &mut Vec::new(), true);
        let mut order: Vec<Ty> = Vec::new();
        for member in &written {
            let canonical = self.canonical(member);
            if !order.contains(&canonical) {
                order.push(canonical);
            }
        }
        order
    }

    /// The component of one type on its own (rule 3), as it appears inside
    /// another component or when the type is a union member with no other
    /// member to be told apart from.
    pub fn component(&self, ty: &Ty) -> Words {
        component(&self.canonical(ty), 0, LiteralForm::First, self)
    }

    /// Appends the members of `ty` to `out`, splicing nested unions and
    /// aliases (rule 1); `null` sets `nullable`. An alias already being
    /// spliced (a union that contains itself directly) stays a member. When
    /// `expand_recursive` is `false` (nested canonicalization), recursive
    /// aliases stay nominal so `type R = (R | int)[]` terminates.
    fn splice(
        &self,
        ty: &Ty,
        out: &mut Vec<Ty>,
        nullable: &mut bool,
        visiting: &mut Vec<Name>,
        expand_recursive: bool,
    ) {
        match ty {
            Ty::Union(items) => {
                for item in items {
                    self.splice(item, out, nullable, visiting, expand_recursive);
                }
            }
            Ty::Null => *nullable = true,
            Ty::TypeAlias(name) if !visiting.contains(name) => match self.pool.get(name) {
                Some(Symbol::TypeAlias(alias)) if expand_recursive || !alias.recursive => {
                    visiting.push(name.clone());
                    self.splice(
                        &alias.resolves_to,
                        out,
                        nullable,
                        visiting,
                        expand_recursive,
                    );
                    visiting.pop();
                }
                _ => out.push(ty.clone()),
            },
            _ => out.push(ty.clone()),
        }
    }

    /// `ty` with every non-recursive alias expanded, nested unions spliced,
    /// deduplicated and sorted, and literals normalized.
    pub fn canonical(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Union(_) => {
                let mut members = Vec::new();
                let mut nullable = false;
                self.splice(ty, &mut members, &mut nullable, &mut Vec::new(), false);
                let mut canonical: Vec<Ty> = Vec::new();
                for member in &members {
                    let member = self.canonical(member);
                    if !canonical.contains(&member) {
                        canonical.push(member);
                    }
                }
                canonical.sort_by_key(ToString::to_string);
                if nullable {
                    canonical.push(Ty::Null);
                }
                match canonical.as_slice() {
                    [only] => only.clone(),
                    _ => Ty::Union(canonical.into()),
                }
            }
            Ty::TypeAlias(name) => match self.pool.get(name) {
                Some(Symbol::TypeAlias(alias)) if !alias.recursive => {
                    self.canonical(&alias.resolves_to)
                }
                _ => ty.clone(),
            },
            Ty::Literal(value, _) => Ty::Literal(value.clone(), Freshness::Regular),
            Ty::List(inner) => Ty::List(Box::new(self.canonical(inner))),
            Ty::Map { key, value } => Ty::Map {
                key: Box::new(self.canonical(key)),
                value: Box::new(self.canonical(value)),
            },
            Ty::Tuple(items) => Ty::Tuple(items.iter().map(|t| self.canonical(t)).collect()),
            Ty::Class(name, args) => Ty::Class(
                name.clone(),
                args.iter().map(|t| self.canonical(t)).collect(),
            ),
            Ty::Interface(name, generics, assoc) => Ty::Interface(
                name.clone(),
                generics.iter().map(|t| self.canonical(t)).collect(),
                assoc
                    .iter()
                    .map(|(k, t)| (k.clone(), self.canonical(t)))
                    .collect(),
            ),
            Ty::Future(value, error) => Ty::Future(
                Box::new(self.canonical(value)),
                Box::new(self.canonical(error)),
            ),
            Ty::Function {
                params,
                ret,
                throws,
            } => Ty::Function {
                params: params
                    .iter()
                    .map(|p| {
                        let mut p = p.clone();
                        p.ty = self.canonical(&p.ty);
                        p
                    })
                    .collect(),
                ret: Box::new(self.canonical(ret)),
                throws: Box::new(self.canonical(throws)),
            },
            _ => ty.clone(),
        }
    }

    /// The components of a union's members, told apart (rule 3): a literal
    /// that collides moves to its next form (bare value, then with its
    /// kind, then a hash); a nominal name that collides gets one more
    /// namespace segment at a time; what still collides is numbered.
    fn components(&self, members: &[Ty]) -> Vec<Words> {
        let mut forms = vec![LiteralForm::First; members.len()];
        let mut depths = vec![0usize; members.len()];
        loop {
            let names: Vec<Words> = members
                .iter()
                .zip(forms.iter().zip(&depths))
                .map(|(member, (form, depth))| component(member, *depth, *form, self))
                .collect();
            // Two components collide when they print the same.
            let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
            for (index, name) in names.iter().enumerate() {
                by_name.entry(name.pascal()).or_default().push(index);
            }
            let mut clashing: Vec<usize> = by_name
                .values()
                .filter(|indices| indices.len() > 1)
                .flatten()
                .copied()
                .collect();
            if clashing.is_empty() {
                return names;
            }
            clashing.sort_unstable();
            let mut progressed = false;
            for &index in &clashing {
                if let Some(next) = forms[index].next(&members[index]) {
                    forms[index] = next;
                    progressed = true;
                } else if depths[index] < namespace_depth(&members[index]) {
                    depths[index] += 1;
                    progressed = true;
                }
            }
            if !progressed {
                // Nothing left to qualify: number colliding members in stable
                // canonical type order so equivalent unions assign the same
                // suffixes regardless of written member order, avoiding any
                // already-allocated spelling.
                let mut names = names;
                let mut order: Vec<usize> = (0..names.len()).collect();
                order.sort_by(|&a, &b| {
                    names[a]
                        .pascal()
                        .cmp(&names[b].pascal())
                        .then_with(|| members[a].to_string().cmp(&members[b].to_string()))
                });
                let mut used: HashSet<String> = HashSet::new();
                for idx in order {
                    let base = names[idx].clone();
                    let mut candidate = base.clone();
                    let mut suffix = 2usize;
                    while !used.insert(candidate.pascal()) {
                        candidate = base.clone();
                        candidate.push(suffix.to_string());
                        suffix += 1;
                    }
                    names[idx] = candidate;
                }
                return names;
            }
        }
    }
}

/// Which spelling of a literal a component uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiteralForm {
    /// The literal's first valid form (for a non-literal, the only one).
    First,
    /// With its kind (`String1`, `BoolTrue`).
    Kind,
    /// A hash of the value (`String3f9a01c2`).
    Hash,
}

impl LiteralForm {
    /// The next form for `ty` after this one, if it has one.
    fn next(self, ty: &Ty) -> Option<LiteralForm> {
        let Ty::Literal(value, _) = ty else {
            return None;
        };
        let has_kind = literal_kind_words(value).is_some();
        let first_is_bare = literal_bare_words(value).is_some();
        match self {
            LiteralForm::First if first_is_bare && has_kind => Some(LiteralForm::Kind),
            LiteralForm::First | LiteralForm::Kind => Some(LiteralForm::Hash),
            LiteralForm::Hash => None,
        }
    }
}

/// How many namespace segments a component of `ty` can be qualified with.
fn namespace_depth(ty: &Ty) -> usize {
    let mut depth = 0;
    crate::visit_type(ty, &mut |t| {
        if let Ty::Class(name, _)
        | Ty::Enum(name)
        | Ty::EnumVariant(name, _)
        | Ty::TypeAlias(name)
        | Ty::Interface(name, ..) = t
        {
            depth = depth.max(namespace_segments(name).len());
        }
    });
    depth
}

/// A nominal name with its innermost `qualify` namespace segments, each
/// segment as `PascalCase` words (`a_b` is `A`, `B`; `_` is no word).
fn nominal(name: &Name, qualify: usize) -> Words {
    let segments = namespace_segments(name);
    let mut words = Words::default();
    for segment in &segments[segments.len().saturating_sub(qualify)..] {
        for part in segment.split(|c: char| !c.is_ascii_alphanumeric()) {
            if !part.is_empty() {
                words.push(capitalize(part));
            }
        }
    }
    words.push(name.name().as_str());
    words
}

/// The component of a canonical type (rule 3).
fn component(ty: &Ty, qualify: usize, form: LiteralForm, namer: &UnionNamer<'_>) -> Words {
    let part = |t: &Ty| component(t, qualify, LiteralForm::First, namer);
    let mut words = Words::default();
    match ty {
        Ty::Int => words.push("Int"),
        Ty::Bigint => words.push("Bigint"),
        Ty::Float => words.push("Float"),
        Ty::String => words.push("String"),
        Ty::Bool => words.push("Bool"),
        Ty::Null => words.push("Null"),
        Ty::Uint8Array => words.push("Uint8Array"),
        Ty::Media(kind) => words.push(match kind {
            baml_base::MediaKind::Image => "Image",
            baml_base::MediaKind::Audio => "Audio",
            baml_base::MediaKind::Video => "Video",
            baml_base::MediaKind::Pdf => "Pdf",
            baml_base::MediaKind::Generic => "Media",
        }),
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } => words.push("Unknown"),
        Ty::Never => words.push("Never"),
        Ty::Type => words.push("Type"),
        Ty::Resource => words.push("Resource"),
        Ty::PromptAst => words.push("Prompt"),
        Ty::Literal(value, _) => return literal_words(value, form),
        Ty::Class(name, args) | Ty::Interface(name, args, _) => {
            for arg in args {
                words.extend(part(arg));
            }
            words.extend(nominal(name, qualify));
        }
        Ty::Enum(name) | Ty::TypeAlias(name) => words.extend(nominal(name, qualify)),
        Ty::EnumVariant(name, variant) => {
            words.extend(nominal(name, qualify));
            words.push(capitalize(variant.as_str()));
        }
        Ty::TypeVar(param) => words.push(param.as_str()),
        Ty::List(inner) => {
            words.extend(part(inner));
            words.push("List");
        }
        Ty::Map { key, value } => {
            words.extend(part(key));
            words.push("To");
            words.extend(part(value));
            words.push("Map");
        }
        Ty::Tuple(items) => {
            for item in items {
                words.extend(part(item));
            }
            words.push("Tuple");
        }
        Ty::Union(items) => {
            // A canonical nested union: an optional, or a union of its own.
            let non_null: Vec<Ty> = items
                .iter()
                .filter(|t| !matches!(t, Ty::Null))
                .cloned()
                .collect();
            if non_null.len() != items.len() {
                words.push("Optional");
            }
            match non_null.as_slice() {
                [only] => words.extend(part(only)),
                _ => {
                    let shape = namer.shape(&Ty::Union(non_null.into()));
                    words.extend(shape.name());
                }
            }
        }
        Ty::Function { params, ret, .. } => {
            for param in params {
                words.extend(part(&param.ty));
            }
            words.push("To");
            words.extend(part(ret));
            words.push("Function");
        }
        Ty::Future(value, _) => {
            words.extend(part(value));
            words.push("Future");
        }
    }
    words
}

/// Components joined by rule 2, capped by rule 4.
fn join_components(components: &[&Words]) -> Words {
    let mut name = Words::default();
    let shown = if components.len() > MAX_NAMED_MEMBERS {
        NAMED_MEMBERS_OF_A_LONG_UNION
    } else {
        components.len()
    };
    for (i, component) in components[..shown].iter().enumerate() {
        if i > 0 {
            name.push("Or");
        }
        name.extend((*component).clone());
    }
    if shown < components.len() {
        name.push("Or");
        name.push((components.len() - shown).to_string());
        name.push("More");
    }
    name
}

/// A literal's component in `form`, falling back to the next form when
/// this one does not exist for the value.
fn literal_words(value: &Literal, form: LiteralForm) -> Words {
    match form {
        LiteralForm::First => literal_bare_words(value)
            .or_else(|| literal_kind_words(value))
            .unwrap_or_else(|| literal_hash_words(value)),
        LiteralForm::Kind => literal_kind_words(value).unwrap_or_else(|| literal_hash_words(value)),
        LiteralForm::Hash => literal_hash_words(value),
    }
}

/// The bare value as a name, when it is one: a string made of ASCII words
/// that starts with a letter, or a bool. Numbers are never bare.
fn literal_bare_words(value: &Literal) -> Option<Words> {
    match value {
        Literal::String(s) => {
            let words = string_words(s)?;
            words.0[0]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                .then_some(words)
        }
        Literal::Bool(b) => Some(Words(vec![if *b { "True" } else { "False" }.to_owned()])),
        Literal::Int(_) | Literal::Bigint(_) | Literal::Float(_) => None,
    }
}

/// The value with its kind: `String1`, `Int1`, `IntNeg1`, `BoolTrue`,
/// `Float1Point5`, `Bigint5`; `None` when the value has no such spelling.
fn literal_kind_words(value: &Literal) -> Option<Words> {
    let mut words = Words::default();
    match value {
        Literal::String(s) => {
            words.push("String");
            words.extend(string_words(s)?);
        }
        Literal::Bool(b) => {
            words.push("Bool");
            words.push(if *b { "True" } else { "False" });
        }
        Literal::Int(i) => {
            words.push("Int");
            if *i < 0 {
                words.push("Neg");
            }
            words.push(i.unsigned_abs().to_string());
        }
        Literal::Bigint(i) => {
            words.push("Bigint");
            let text = i.to_string();
            let digits = match text.strip_prefix('-') {
                Some(digits) => {
                    words.push("Neg");
                    digits
                }
                None => text.as_str(),
            };
            if digits.len() > MAX_LITERAL_NAME_LEN {
                return None;
            }
            words.push(digits);
        }
        Literal::Float(text) => {
            words.push("Float");
            let mut digits = String::new();
            for c in text.chars() {
                match c {
                    '0'..='9' => digits.push(c),
                    '-' | '.' | 'e' | 'E' | '+' => {
                        if !digits.is_empty() {
                            words.push(std::mem::take(&mut digits));
                        }
                        match c {
                            '-' => words.push("Neg"),
                            '.' => words.push("Point"),
                            'e' | 'E' => words.push("E"),
                            _ => {}
                        }
                    }
                    _ => return None,
                }
            }
            if !digits.is_empty() {
                words.push(digits);
            }
            if words.pascal().len() > MAX_LITERAL_NAME_LEN {
                return None;
            }
        }
    }
    Some(words)
}

/// The last resort: the kind and the first 8 hex digits of the SHA-256 of
/// the value's text.
fn literal_hash_words(value: &Literal) -> Words {
    let (kind, text) = match value {
        Literal::String(s) => ("String", s.clone()),
        Literal::Bool(b) => ("Bool", b.to_string()),
        Literal::Int(i) => ("Int", i.to_string()),
        Literal::Bigint(i) => ("Bigint", i.to_string()),
        Literal::Float(f) => ("Float", f.clone()),
    };
    let digest = Sha256::digest(text.as_bytes());
    let hex: String = digest.iter().take(4).fold(String::new(), |mut hex, b| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
        hex
    });
    Words(vec![kind.to_owned(), hex])
}

/// A string literal's words: its ASCII letters and digits, split at every
/// other character; `None` when it has none or the name would be too long.
fn string_words(s: &str) -> Option<Words> {
    let words: Vec<String> = s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(capitalize)
        .collect();
    let len: usize = words.iter().map(String::len).sum();
    (!words.is_empty() && len <= MAX_LITERAL_NAME_LEN).then_some(Words(words))
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
#[path = "union_names_tests.rs"]
mod tests;
