//! Leaves out what nothing uses. The port of a workspace has all of its
//! members, and of the crates they depend on, and of the copies of generic
//! functions made for calls, only what the members reach.

use std::collections::{BTreeMap, BTreeSet};

use baml_codegen::{Item, Ty};

use crate::cx::Cx;

/// The items of `items` to write, each with its namespace. `is_dependency`
/// says whether the crate with that top-level namespace is only depended on,
/// and `copies` has the full names of copies.
pub(crate) fn only(
    mut items: Vec<(Vec<String>, Item)>,
    is_dependency: &dyn Fn(&str) -> bool,
    copies: &BTreeSet<String>,
) -> Vec<(Vec<String>, Item)> {
    let mut named: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    // An implementation is used once its interface and its target both are.
    let mut impls: Vec<(usize, Vec<String>)> = vec![];
    let mut work = vec![];
    let all: BTreeSet<String> = items
        .iter()
        .filter_map(|(ns, item)| Some(Cx::qualify(ns, name(item)?)))
        .collect();
    for (i, (ns, item)) in items.iter().enumerate() {
        let full = name(item).map(|name| Cx::qualify(ns, name));
        let copy = full.as_ref().is_some_and(|full| copies.contains(full));
        if !ns.first().is_some_and(|c| is_dependency(c)) && !copy {
            work.push(i);
        } else if let Some(name) = name(item) {
            named.entry(Cx::qualify(ns, name)).or_default().push(i);
        } else if let Some(heads) = heads(item) {
            let full = |head: String| {
                let full = Cx::qualify(ns, &head);
                if all.contains(&full) { full } else { head }
            };
            impls.push((i, heads.into_iter().map(full).collect()));
        } else {
            work.push(i);
        }
    }
    let mut used: BTreeSet<usize> = work.iter().copied().collect();
    loop {
        while let Some(i) = work.pop() {
            let (ns, item) = &mut items[i];
            item.visit_names(&mut |_, name| {
                // An item can name others of its namespace by that alone.
                let full = Cx::qualify(ns, name);
                for name in [name.as_str(), &full] {
                    // A name can go on to a method or a variant.
                    let ends = name.match_indices('.').map(|(end, _)| end);
                    for end in ends.chain([name.len()]) {
                        let of = named.get(&name[..end]).into_iter().flatten();
                        work.extend(of.filter(|i| used.insert(**i)));
                    }
                }
            });
        }
        let is_used = |name: &String| {
            named
                .get(name)
                .is_none_or(|of| of.iter().any(|i| used.contains(i)))
        };
        let (now, later): (Vec<_>, Vec<_>) = impls
            .into_iter()
            .partition(|(_, heads)| heads.iter().all(is_used));
        impls = later;
        if now.is_empty() {
            break;
        }
        work.extend(now.iter().map(|(i, _)| *i));
        used.extend(now.into_iter().map(|(i, _)| i));
    }
    let mut at = 0;
    items.retain(|_| {
        at += 1;
        used.contains(&(at - 1))
    });
    items
}

/// The name `item` declares.
pub(crate) fn name(item: &Item) -> Option<&str> {
    match item {
        Item::Alias(name, _)
        | Item::Class(name, _)
        | Item::RustClass { name, .. }
        | Item::Const(name, ..)
        | Item::Enum(name, _)
        | Item::Interface { name, .. } => Some(name),
        Item::Function(f) => Some(&f.name),
        Item::Generic(_, item) | Item::Bounded(_, item) => name(item),
        Item::Comment(_) | Item::Test(..) | Item::Implements { .. } => None,
    }
}

/// The names of the interface and the target of an implementation.
fn heads(item: &Item) -> Option<Vec<String>> {
    let head = |t: &Ty| match t {
        Ty::Named(name) | Ty::Apply(name, _) => Some(name.clone()),
        _ => None,
    };
    match item {
        Item::Implements {
            interface, target, ..
        } => Some([interface, target].into_iter().filter_map(head).collect()),
        Item::Generic(_, item) | Item::Bounded(_, item) => heads(item),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use baml_codegen::{Body, Function};

    use super::*;

    fn class(name: &str, field: Ty) -> Item {
        Item::Class(name.into(), vec![("f".into(), field)])
    }

    fn implements(interface: &str, target: Ty, uses: &str) -> Item {
        Item::Implements {
            params: vec![],
            interface: Ty::Named(interface.into()),
            target,
            types: vec![],
            methods: vec![Item::Function(Function {
                name: "m".into(),
                params: vec![("x".into(), Ty::Named(uses.into()))],
                result: Ty::Void,
                body: Body::Declared,
            })],
        }
    }

    #[test]
    fn keeps_what_members_and_their_copies_reach() {
        let interface = |name: &str| Item::Interface {
            name: name.into(),
            params: vec![],
            requires: vec![],
            types: vec![],
            methods: vec![],
        };
        let ty = |name: &str| Ty::Named(name.into());
        let items = [
            ("app", class("Main", ty("root.dep.A"))),
            ("app", class("Alone", ty("Copied"))),
            ("app", class("Copied", Ty::Int)),
            ("app", class("Uncalled", Ty::Int)),
            ("dep", class("A", ty("Near"))),
            ("dep", class("B", Ty::Int)),
            ("dep", class("Near", ty("root.dep.I"))),
            ("dep", class("OfImpl", Ty::Int)),
            ("dep", class("OfUnused", Ty::Int)),
            ("dep", interface("I")),
            ("dep", interface("J")),
            (
                "dep",
                implements("root.dep.I", ty("root.dep.A"), "root.dep.OfImpl"),
            ),
            (
                "dep",
                implements("root.dep.I", ty("root.dep.B"), "root.dep.OfUnused"),
            ),
            (
                "dep",
                implements("root.dep.J", Ty::Int, "root.dep.OfUnused"),
            ),
            (
                "dep",
                implements("baml.ToString", Ty::Int, "root.dep.OfImpl"),
            ),
        ];
        let items = items.map(|(ns, item)| (vec![ns.to_owned()], item));
        let copies = ["root.app.Copied", "root.app.Uncalled"].map(String::from);
        let kept = only(items.into(), &|c| c == "dep", &copies.into());
        let names: Vec<_> = kept.iter().filter_map(|(_, i)| name(i)).collect();
        assert_eq!(
            names,
            ["Main", "Alone", "Copied", "A", "Near", "OfImpl", "I"]
        );
        assert_eq!(kept.len(), 9);
    }
}
