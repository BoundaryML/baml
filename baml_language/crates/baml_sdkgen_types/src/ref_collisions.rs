//! Target-aware `*Ref` companion name collision checks for Bridge3 codegen.
//!
//! Pure BAML programs are unconstrained (no HIR diagnostic for `*Ref` names);
//! collisions are enforced as a hard error during `baml bridge build` / SDK
//! generation against each target SDK's emitted symbol table.

use std::{borrow::Cow, fmt};

use crate::{Case, Name, NamingConvention, Symbol, SymbolPool, namespace_segments};

/// Built-in Bridge3 handle types exported at the SDK root.
pub const BUILTIN_REF_NAMES: &[&str] = &[
    "ListRef",
    "MapRef",
    "TupleRef",
    "FutureRef",
    "FnRef",
    "WeakRef",
    "BamlWeakRef",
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
            "symbol `{}` emits `{}` which collides with {} ({})",
            self.class_fqn, self.ref_name, self.conflicting_symbol, self.reason
        )
    }
}

impl std::error::Error for RefNameCollision {}

/// Validates that no root-namespace user symbol in `pool` collides with a
/// built-in Bridge3 handle type exported at the SDK root under `target`'s
/// naming rules.
pub fn validate_ref_collisions(
    pool: &SymbolPool,
    target: RefCollisionTarget,
    naming: NamingConvention,
) -> Result<(), Vec<RefNameCollision>> {
    let reserved: &[&str] = match target {
        RefCollisionTarget::TypeScript => &[
            "ListRef",
            "MapRef",
            "TupleRef",
            "FutureRef",
            "FnRef",
            "BamlWeakRef",
        ],
        _ => &[
            "ListRef",
            "MapRef",
            "TupleRef",
            "FutureRef",
            "FnRef",
            "WeakRef",
        ],
    };

    let mut root_entries: Vec<(&Name, &Symbol)> = pool
        .iter()
        .filter(|(name, _)| namespace_segments(name).is_empty())
        .collect();
    root_entries.sort_by_key(|(name, _)| *name);

    let mut collisions = Vec::new();
    for (name, symbol) in root_entries {
        let raw = name.name().as_str();
        let emitted = match symbol {
            Symbol::Class(_) | Symbol::Enum(_) | Symbol::TypeAlias(_) | Symbol::Interface(_) => {
                Some(target.spell_type(raw, naming).into_owned())
            }
            Symbol::Function(_) => target.spell_function(raw, naming).map(Cow::into_owned),
        };
        if let Some(emitted) = emitted
            && reserved.contains(&emitted.as_str())
        {
            collisions.push(RefNameCollision {
                class_fqn: name.to_string(),
                ref_name: emitted.clone(),
                conflicting_symbol: format!("built-in handle `{emitted}`"),
                reason: format!(
                    "`{emitted}` is reserved by the {} SDK runtime at the root namespace",
                    target.label()
                ),
            });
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
    use crate::{Class, ClassCrossing, Origin};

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

    #[test]
    fn allows_foo_and_foo_ref_coexistence_and_rejects_builtin_root_collisions() {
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
            assert!(
                validate_ref_collisions(&pool, target, NamingConvention::PreserveCase).is_ok(),
                "{target:?}"
            );
        }

        // Root `class ListRef` collides with built-in `ListRef`.
        let mut pool2 = SymbolPool::new();
        let (k1, v1) = class_sym(local_name(&[], "ListRef"));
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

        // Nested package `reflect.kinds.ListRef` does NOT collide with root `ListRef`.
        let mut pool3 = SymbolPool::new();
        let reflect_list = Name::new(
            BaseName::new("reflect"),
            vec![BaseName::new("kinds")],
            BaseName::new("ListRef"),
        );
        let (k1, v1) = class_sym(reflect_list);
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
