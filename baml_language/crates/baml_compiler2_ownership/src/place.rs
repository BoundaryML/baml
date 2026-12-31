//! Where a value sits: a name, a field inside it, or an element of a list.

use baml_base::Name;
use baml_type::Ty;

/// One declaration of a name, as one pass over a body sees it. A loop's body
/// declares its names again on every pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct NameId(pub(crate) u32);

/// A name and the fields after it, up to the first element of a list or a map:
/// two elements are never told apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Path {
    pub(crate) root: NameId,
    pub(crate) fields: Vec<Name>,
    /// This is an element of what `fields` lead to, or something inside one.
    pub(crate) element: bool,
}

impl Path {
    pub(crate) fn name(root: NameId) -> Self {
        Self {
            root,
            fields: Vec::new(),
            element: false,
        }
    }

    /// Whether this is all of the name, not a part of its value.
    pub(crate) fn is_whole(&self) -> bool {
        self.fields.is_empty() && !self.element
    }

    pub(crate) fn enter_field(&mut self, field: Name) {
        if !self.element {
            self.fields.push(field);
        }
    }

    pub(crate) fn enter_element(&mut self) {
        self.element = true;
    }

    /// Whether changing one of the two may change the other.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root && overlap(&self.fields, &other.fields)
    }
}

/// Whether one of two field paths leads to the other, or both are the same.
pub(crate) fn overlap(a: &[Name], b: &[Name]) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// A place an expression names, with what the check asks about it.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub(crate) path: Path,
    pub(crate) ty: Ty,
    /// It is, or is inside, a field without `mut`.
    pub(crate) frozen: bool,
    /// As messages write it: `cart.items`.
    pub(crate) written: String,
}

impl Place {
    pub(crate) fn enter_field(&mut self, field: &Name, mutable: bool, ty: Ty) {
        self.path.enter_field(field.clone());
        self.written = format!("{}.{field}", self.written);
        self.frozen |= !mutable;
        self.ty = ty;
    }

    pub(crate) fn enter_element(&mut self, ty: Ty) {
        self.path.enter_element();
        self.ty = ty;
    }
}
