//! Target-aware `*Ref` companion name collision checks for Bridge3 codegen.
//!
//! Pure BAML programs are unconstrained (no HIR diagnostic for `*Ref` names);
//! collisions are enforced as a hard error during `baml bridge build` / SDK
//! generation against each target SDK's emitted symbol table.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use crate::{Case, ClassCrossing, Name, NamingConvention, Symbol, SymbolPool, namespace_segments};

/// Built-in Bridge3 handle types exported at the SDK root.
pub const BUILTIN_REF_NAMES: &[&str] = &[
    "ListRef",
    "MapRef",
    "BytesRef",
    "StringRef",
    "BigIntRef",
    "TupleRef",
    "FutureRef",
    "FnRef",
    "WeakRef",
];

/// Target SDK language whose emitted naming rules are validated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefCollisionTarget {
    Rust,
    Python,
    TypeScript,
    Go,
}

impl RefCollisionTarget {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::TypeScript => "TypeScript",
            Self::Go => "Go",
        }
    }

    fn spell_type<'a>(self, raw: &'a str, naming: NamingConvention) -> Cow<'a, str> {
        match self {
            Self::Rust | Self::Python => naming.spell(raw, Case::UpperCamel),
            Self::TypeScript => Cow::Borrowed(raw),
            Self::Go => spell_go_exported(raw, naming),
        }
    }

    fn spell_function<'a>(self, raw: &'a str, naming: NamingConvention) -> Option<Cow<'a, str>> {
        match self {
            // Rust types and free functions occupy distinct namespaces.
            Self::Rust => None,
            Self::Python => Some(naming.spell(raw, Case::Snake)),
            Self::TypeScript => Some(Cow::Borrowed(raw)),
            Self::Go => Some(spell_go_exported(raw, naming)),
        }
    }

    fn spell_child_namespace<'a>(
        self,
        raw: &'a str,
        naming: NamingConvention,
    ) -> Option<Cow<'a, str>> {
        match self {
            // Go puts sub-namespaces in separate sub-packages, not symbols inside the parent package.
            Self::Go => None,
            Self::Rust | Self::Python => Some(naming.spell(raw, Case::Snake)),
            Self::TypeScript => Some(Cow::Borrowed(raw)),
        }
    }
}

fn spell_go_exported<'a>(raw: &'a str, naming: NamingConvention) -> Cow<'a, str> {
    match naming {
        NamingConvention::Language => Case::UpperCamel.apply(raw),
        NamingConvention::PreserveCase => {
            let mut chars = raw.chars();
            match chars.next() {
                Some(first) if first.is_lowercase() => {
                    let mut out = String::with_capacity(raw.len());
                    out.extend(first.to_uppercase());
                    out.push_str(chars.as_str());
                    Cow::Owned(out)
                }
                _ => Cow::Borrowed(raw),
            }
        }
    }
}

/// A hard collision between a generated `<Class>Ref` handle type and another
/// emitted symbol or built-in Bridge3 handle name in the same target scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefNameCollision {
    pub class_fqn: String,
    pub ref_name: String,
    pub conflicting_symbol: String,
    pub reason: String,
}

impl fmt::Display for RefNameCollision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "class `{}` generates handle type `{}` which collides with {} ({})",
            self.class_fqn, self.ref_name, self.conflicting_symbol, self.reason
        )
    }
}

impl std::error::Error for RefNameCollision {}

/// Validates that no concrete non-generic `ClassCrossing::Fields` class in
/// `pool` produces a `<Class>Ref` handle name that collides with another
/// emitted symbol in the same namespace (or with a built-in Bridge3 handle
/// type at the SDK root) under `target`'s naming rules.
pub fn validate_ref_collisions(
    pool: &SymbolPool,
    target: RefCollisionTarget,
    naming: NamingConvention,
) -> Result<(), Vec<RefNameCollision>> {
    // Group symbols by emitted namespace segments, deterministically sorted by FQN.
    let mut symbols_by_ns: BTreeMap<Vec<String>, Vec<(&Name, &Symbol)>> = BTreeMap::new();
    let mut child_ns_by_parent: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();

    for (name, symbol) in pool {
        let ns = namespace_segments(name);
        symbols_by_ns
            .entry(ns.clone())
            .or_default()
            .push((name, symbol));
        for depth in 0..ns.len() {
            let parent = ns[..depth].to_vec();
            child_ns_by_parent
                .entry(parent)
                .or_default()
                .insert(ns[depth].clone());
        }
    }
    for entries in symbols_by_ns.values_mut() {
        entries.sort_by_key(|(name, _)| *name);
    }

    let mut collisions = Vec::new();

    for (ns, entries) in &symbols_by_ns {
        // Map emitted identifier -> list of `(source_fqn, kind_label)` in this scope.
        let mut occupied: BTreeMap<String, Vec<(String, &'static str)>> = BTreeMap::new();
        for (name, symbol) in entries {
            let raw = name.name().as_str();
            match symbol {
                Symbol::Class(_) => {
                    let emitted = target.spell_type(raw, naming).into_owned();
                    occupied
                        .entry(emitted)
                        .or_default()
                        .push((name.to_string(), "class"));
                }
                Symbol::Enum(_) => {
                    let emitted = target.spell_type(raw, naming).into_owned();
                    occupied
                        .entry(emitted)
                        .or_default()
                        .push((name.to_string(), "enum"));
                }
                Symbol::TypeAlias(_) => {
                    let emitted = target.spell_type(raw, naming).into_owned();
                    occupied
                        .entry(emitted)
                        .or_default()
                        .push((name.to_string(), "type alias"));
                }
                Symbol::Interface(_) => {
                    let emitted = target.spell_type(raw, naming).into_owned();
                    occupied
                        .entry(emitted)
                        .or_default()
                        .push((name.to_string(), "interface"));
                }
                Symbol::Function(_) => {
                    if let Some(emitted) = target.spell_function(raw, naming) {
                        occupied
                            .entry(emitted.into_owned())
                            .or_default()
                            .push((name.to_string(), "function"));
                    }
                }
            }
        }
        if let Some(children) = child_ns_by_parent.get(ns) {
            for child in children {
                if let Some(emitted) = target.spell_child_namespace(child, naming) {
                    let child_fqn = if ns.is_empty() {
                        child.clone()
                    } else {
                        format!("{}.{child}", ns.join("."))
                    };
                    occupied
                        .entry(emitted.into_owned())
                        .or_default()
                        .push((child_fqn, "child namespace"));
                }
            }
        }

        // Check every concrete non-generic `ClassCrossing::Fields` class's `<Class>Ref` name.
        let mut generated_refs: BTreeMap<String, String> = BTreeMap::new();
        for (name, symbol) in entries {
            let Symbol::Class(class) = symbol else {
                continue;
            };
            if class.crossing != ClassCrossing::Fields || !class.generic_params.is_empty() {
                continue;
            }
            let type_name = target.spell_type(name.name().as_str(), naming);
            let ref_name = format!("{type_name}Ref");

            if ns.is_empty() && BUILTIN_REF_NAMES.contains(&ref_name.as_str()) {
                collisions.push(RefNameCollision {
                    class_fqn: name.to_string(),
                    ref_name: ref_name.clone(),
                    conflicting_symbol: format!("built-in handle `{ref_name}`"),
                    reason: format!(
                        "`{ref_name}` is reserved by the {} SDK runtime at the root namespace",
                        target.label()
                    ),
                });
            }

            if let Some(existing) = occupied.get(&ref_name) {
                for (other_fqn, kind) in existing {
                    collisions.push(RefNameCollision {
                        class_fqn: name.to_string(),
                        ref_name: ref_name.clone(),
                        conflicting_symbol: format!("{kind} `{other_fqn}`"),
                        reason: format!(
                            "same emitted identifier `{ref_name}` in {} SDK",
                            target.label()
                        ),
                    });
                }
            }

            if let Some(prev_class) = generated_refs.insert(ref_name.clone(), name.to_string()) {
                collisions.push(RefNameCollision {
                    class_fqn: name.to_string(),
                    ref_name: ref_name.clone(),
                    conflicting_symbol: format!("class `{prev_class}`"),
                    reason: format!("both classes emit `{ref_name}` in {} SDK", target.label()),
                });
            }
        }
    }

    if collisions.is_empty() {
        Ok(())
    } else {
        Err(collisions)
    }
}

/// Renders one or more [`RefNameCollision`]s into a concise multi-line error message.
pub fn format_ref_collisions(
    target: RefCollisionTarget,
    collisions: &[RefNameCollision],
) -> String {
    let mut out = format!(
        "{} SDK code generation failed due to `*Ref` handle name collision(s):",
        target.label()
    );
    for collision in collisions {
        out.push_str("\n  - ");
        out.push_str(&collision.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

    use super::*;
    use crate::{Class, Enum, Function, Origin, Ty};

    fn origin() -> Origin {
        Origin {
            source_file_path: "test.baml".into(),
            span_start: 0,
        }
    }

    fn local_name(ns: &[&str], leaf: &str) -> Name {
        Name::new(
            BaseName::new("user"),
            ns.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(leaf),
        )
    }

    fn class_sym(name: Name) -> (Name, Symbol) {
        (
            name.clone(),
            Symbol::Class(Class {
                name,
                generic_params: vec![],
                docstring: None,
                properties: vec![],
                crossing: ClassCrossing::Fields,
                json_omit_nulls: false,
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(),
            }),
        )
    }

    fn fn_sym(name: Name) -> (Name, Symbol) {
        (
            name.clone(),
            Symbol::Function(Function {
                name: name.name().clone(),
                generic_params: vec![],
                docstring: None,
                arguments: vec![],
                return_type: Ty::Int,
                throws: None,
                watchers: vec![],
                origin: origin(),
            }),
        )
    }

    fn enum_sym(name: Name) -> (Name, Symbol) {
        (
            name.clone(),
            Symbol::Enum(Enum {
                name,
                docstring: None,
                variants: vec![],
                origin: origin(),
            }),
        )
    }

    #[test]
    fn detects_exact_class_ref_collision_across_all_targets() {
        let mut pool = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "Foo"));
        let (k2, v2) = class_sym(local_name(&[], "FooRef"));
        pool.insert(k1, v1);
        pool.insert(k2, v2);

        for target in [
            RefCollisionTarget::Rust,
            RefCollisionTarget::Python,
            RefCollisionTarget::TypeScript,
            RefCollisionTarget::Go,
        ] {
            let errs =
                validate_ref_collisions(&pool, target, NamingConvention::PreserveCase).unwrap_err();
            assert_eq!(errs.len(), 1, "{target:?}");
            assert_eq!(errs[0].ref_name, "FooRef");
        }
    }

    #[test]
    fn detects_go_pascal_case_collisions() {
        // `class foo` + `function foo_ref` -> both emit `FooRef` in Go Language mode.
        let mut pool = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "foo"));
        let (k2, v2) = fn_sym(local_name(&[], "foo_ref"));
        pool.insert(k1, v1);
        pool.insert(k2, v2);

        let errs =
            validate_ref_collisions(&pool, RefCollisionTarget::Go, NamingConvention::Language)
                .unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].ref_name, "FooRef");
        assert!(errs[0].conflicting_symbol.contains("function"));

        // `class foo` + `class FooRef` -> collides in Go even under PreserveCase.
        let mut pool2 = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "foo"));
        let (k2, v2) = class_sym(local_name(&[], "FooRef"));
        pool2.insert(k1, v1);
        pool2.insert(k2, v2);
        let errs2 = validate_ref_collisions(
            &pool2,
            RefCollisionTarget::Go,
            NamingConvention::PreserveCase,
        )
        .unwrap_err();
        assert_eq!(errs2.len(), 1);
        assert_eq!(errs2[0].ref_name, "FooRef");
    }

    #[test]
    fn detects_child_namespace_and_builtin_collisions() {
        // Child namespace `FooRef` shadows `class Foo` -> `FooRef`.
        let mut pool = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "Foo"));
        let (k2, v2) = enum_sym(local_name(&["FooRef"], "Bar"));
        pool.insert(k1, v1);
        pool.insert(k2, v2);

        let errs = validate_ref_collisions(
            &pool,
            RefCollisionTarget::TypeScript,
            NamingConvention::PreserveCase,
        )
        .unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].conflicting_symbol.contains("child namespace"));

        // Root `class List` collides with built-in `ListRef`.
        let mut pool2 = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "List"));
        pool2.insert(k1, v1);
        for target in [
            RefCollisionTarget::Rust,
            RefCollisionTarget::Python,
            RefCollisionTarget::TypeScript,
            RefCollisionTarget::Go,
        ] {
            let errs =
                validate_ref_collisions(&pool2, target, NamingConvention::Language).unwrap_err();
            assert_eq!(errs.len(), 1, "{target:?}");
            assert_eq!(errs[0].ref_name, "ListRef");
        }

        // Nested package `reflect.kinds.Map` does NOT collide with root `MapRef`.
        let mut pool3 = SymbolPool::new();
        let reflect_map = Name::new(
            BaseName::new("reflect"),
            vec![BaseName::new("kinds")],
            BaseName::new("Map"),
        );
        let (k1, v1) = class_sym(reflect_map);
        pool3.insert(k1, v1);
        for target in [
            RefCollisionTarget::Rust,
            RefCollisionTarget::Python,
            RefCollisionTarget::TypeScript,
            RefCollisionTarget::Go,
        ] {
            assert!(
                validate_ref_collisions(&pool3, target, NamingConvention::Language).is_ok(),
                "{target:?}"
            );
        }
    }
}
