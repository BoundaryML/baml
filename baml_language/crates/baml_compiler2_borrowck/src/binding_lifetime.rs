//! `binding_lifetime` compile-time inspection (§5 of `ownership.md`).
//!
//! Represents the exact [`BindingLevel`], `depends_on` list, and optional `reason`
//! computed from the borrow state WITHOUT counting as a use.

use baml_compiler2_ast::ExprId;
use rustc_hash::FxHashMap;

/// Ordered from most restricted (`DoesNotExist`) to most permissive (`Owns`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BindingLevel {
    DoesNotExist = 0,
    Blocked = 1,
    Borrows = 2,
    BorrowMut = 3,
    Owns = 4,
}

impl BindingLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DoesNotExist => "DoesNotExist",
            Self::Blocked => "Blocked",
            Self::Borrows => "Borrows",
            Self::BorrowMut => "BorrowMut",
            Self::Owns => "Owns",
        }
    }
}

/// Compile-time result recorded for each `binding_lifetime(...)` query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingLifetimeInfo {
    pub level: BindingLevel,
    pub depends_on: Vec<String>,
    pub reason: Option<String>,
}

impl BindingLifetimeInfo {
    /// Merge `info` into `map[expr]`, keeping the most restrictive [`BindingLevel`],
    /// unioning `depends_on`, and merging `reason` on equal levels.
    pub(crate) fn merge_into(map: &mut FxHashMap<ExprId, Self>, expr: ExprId, info: Self) {
        match map.get_mut(&expr) {
            Some(old) if old.level < info.level => {}
            Some(old) if old.level == info.level => {
                for dep in info.depends_on {
                    if !old.depends_on.contains(&dep) {
                        old.depends_on.push(dep);
                    }
                }
                match (&mut old.reason, info.reason) {
                    (None, Some(r)) => old.reason = Some(r),
                    (Some(existing), Some(r)) if !existing.contains(&r) => {
                        existing.push_str("; ");
                        existing.push_str(&r);
                    }
                    _ => {}
                }
            }
            _ => {
                map.insert(expr, info);
            }
        }
    }
}
