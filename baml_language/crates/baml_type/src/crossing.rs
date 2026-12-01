//! How a value crosses the host boundary: an instance of a class
//! ([`ClassCrossing`]), and whether a value of a type can cross at all
//! ([`type_crossing`], which decides a function's [`HostVerdict`]).

use baml_base::{LangItem, LangRoots, MediaKind, Name, lang_item};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{DeclName, Head, Ty, normalize::TypeContext};

/// How an instance of a class crosses the host boundary, decided once per
/// declaration by the compiler ([`Self::of_declaration`]) and read by the
/// engine, the code generators and the host-side walker alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ClassCrossing {
    /// By its fields: a host reads an instance as plain data and may build
    /// one.
    Fields,
    /// As a reference to the engine's instance alone: a standard-library
    /// capability whose fields are the runtime's own (a compiled package),
    /// which a host holds and passes back but never reads into.
    Opaque,
    /// The live `ai.stream.Stream` capability, as a reference.
    Stream,
    /// The live `ai.FunctionSpec` capability, as a reference.
    FunctionSpec,
    /// A media value, carried by its own wire arm.
    Media(MediaKind),
    /// A rendered `ai.Prompt`, carried by its own wire arm.
    Prompt,
}

impl ClassCrossing {
    /// The crossing of the class `head`: a standard-library class with a
    /// rule of its own ([`BoundaryClass`], a media wrapper) crosses by that
    /// rule; any other class crosses by its fields.
    pub fn of_declaration(lang: LangRoots, head: &DeclName) -> Self {
        let is = |item: LangItem| DeclName::of_lang_item(lang, item).as_ref() == Some(head);
        if let Some(kind) = MediaKind::ALL
            .into_iter()
            .find(|kind| kind.wrapper_class().is_some_and(is))
        {
            return Self::Media(kind);
        }
        BoundaryClass::ALL
            .into_iter()
            .find(|class| is(class.item()))
            .map_or(Self::Fields, BoundaryClass::crossing)
    }

    /// Whether a host may build an instance from its fields.
    pub const fn host_builds(self) -> bool {
        match self {
            Self::Fields => true,
            Self::Opaque | Self::Stream | Self::FunctionSpec | Self::Media(_) | Self::Prompt => {
                false
            }
        }
    }
}

/// The standard-library classes whose crossing is their own rather than
/// their fields', by identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundaryClass {
    /// `ai.Prompt`.
    Prompt,
    /// `ai.stream.Stream`.
    Stream,
    /// `ai.FunctionSpec`.
    FunctionSpec,
    /// `reflect.Package`.
    Package,
    /// `reflect.CompileArtifact`.
    CompileArtifact,
}

impl BoundaryClass {
    /// Every class with a rule of its own.
    pub const ALL: [Self; 5] = [
        Self::Prompt,
        Self::Stream,
        Self::FunctionSpec,
        Self::Package,
        Self::CompileArtifact,
    ];

    /// The class, by identity.
    pub const fn item(self) -> LangItem {
        match self {
            Self::Prompt => lang_item!(Ai: Prompt),
            Self::Stream => lang_item!(Ai: stream.Stream),
            Self::FunctionSpec => lang_item!(Ai: FunctionSpec),
            Self::Package => lang_item!(Reflect: Package),
            Self::CompileArtifact => lang_item!(Reflect: CompileArtifact),
        }
    }

    /// How an instance of the class crosses.
    pub const fn crossing(self) -> ClassCrossing {
        match self {
            Self::Prompt => ClassCrossing::Prompt,
            Self::Stream => ClassCrossing::Stream,
            Self::FunctionSpec => ClassCrossing::FunctionSpec,
            Self::Package | Self::CompileArtifact => ClassCrossing::Opaque,
        }
    }
}

// ── Whether a type crosses ───────────────────────────────────────────────────

/// Whether a host may call a function: it may when every parameter a host
/// passes, and the result, can cross ([`Self::of_signature`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostVerdict<H: Clone = DeclName> {
    Crosses,
    Withheld(Reason<H>),
}

impl<H: Head> HostVerdict<H> {
    /// The verdict on a function with these parameters (the ones a host
    /// passes, in declaration order) and this result: withheld at the first
    /// parameter whose type cannot cross ([`type_crossing`]), else when the
    /// result holds a map whose keys are not strings. A `never` result
    /// withholds nothing: such a call returns no value, it throws.
    pub fn of_signature<'a, C: TypeContext<H>>(
        params: impl IntoIterator<Item = (&'a Name, &'a Ty<H>)>,
        ret: &Ty<H>,
        ctx: &C,
    ) -> Self
    where
        H: 'a,
    {
        for (name, ty) in params {
            if let Err(why) = type_crossing(ty, ctx) {
                return Self::Withheld(Reason {
                    param: Some(name.clone()),
                    why,
                });
            }
        }
        match non_string_key_map(ret, ctx) {
            Some(map) => Self::Withheld(Reason {
                param: None,
                why: Uncrossable::MapKey(map),
            }),
            None => Self::Crosses,
        }
    }
}

/// Why a function is withheld from hosts: the first position whose type
/// cannot cross, parameters in declaration order and the result last.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Reason<H: Clone = DeclName> {
    /// The parameter, or `None` for the result.
    pub param: Option<Name>,
    pub why: Uncrossable<H>,
}

/// Why a value of a type cannot cross the host boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Uncrossable<H: Clone = DeclName> {
    /// This map type, whose keys are not strings: the boundary carries
    /// string keys only.
    MapKey(Ty<H>),
    /// `never` (or a union of nothing else): no value inhabits it.
    Never,
}

/// Whether a value of type `ty` can cross the host boundary. The rule is the
/// one the boundary enforces today and nothing stricter:
///
/// - a map whose key type is not a string ([`crate::normalize::is_string_key`],
///   the engine's own test) cannot cross, wherever it sits in `ty` (inside a
///   list, a class's arguments, a callback's parameters); a key that is a type
///   parameter is decided where the call binds it, so it does not withhold;
/// - `never` cannot cross, since no value has it; inside another type it is
///   harmless (`never[]` is the empty list);
/// - everything else crosses, some of it only as a handle the engine gave out.
///
/// Recursive aliases are not expanded: their bodies are checked where they
/// are declared.
pub fn type_crossing<H: Head, C: TypeContext<H>>(
    ty: &Ty<H>,
    ctx: &C,
) -> Result<(), Uncrossable<H>> {
    if uninhabited(ty) {
        return Err(Uncrossable::Never);
    }
    match non_string_key_map(ty, ctx) {
        Some(map) => Err(Uncrossable::MapKey(map)),
        None => Ok(()),
    }
}

/// `never`, or a union of nothing but `never`.
fn uninhabited<H: Clone>(ty: &Ty<H>) -> bool {
    match ty {
        Ty::Never => true,
        Ty::Union(members) => members.iter().all(uninhabited),
        _ => false,
    }
}

/// The first map in `ty`, outermost first, whose key type is not a string.
fn non_string_key_map<H: Head, C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Option<Ty<H>> {
    if let Ty::Map { key, .. } = ty
        && !matches!(**key, Ty::TypeVar(_))
        && !crate::normalize::is_string_key(key, ctx)
    {
        return Some(ty.clone());
    }
    let mut found = None;
    ty.visit_children(&mut |child| {
        if found.is_none() {
            found = non_string_key_map(child, ctx);
        }
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TypeName;

    fn map(key: Ty<TypeName>) -> Ty<TypeName> {
        Ty::Map {
            key: Box::new(key),
            value: Box::new(Ty::String),
        }
    }

    #[test]
    #[expect(deprecated, reason = "the rule needs no facts for these spelled types")]
    fn non_string_map_keys_and_never_do_not_cross() {
        let ctx = crate::normalize::NoFacts;
        assert_eq!(type_crossing(&map(Ty::String), &ctx), Ok(()));
        assert_eq!(
            type_crossing(&map(Ty::Int), &ctx),
            Err(Uncrossable::MapKey(map(Ty::Int)))
        );
        // Found wherever it sits.
        let nested = Ty::List(Box::new(map(Ty::Int)));
        assert_eq!(
            type_crossing(&nested, &ctx),
            Err(Uncrossable::MapKey(map(Ty::Int)))
        );
        assert_eq!(
            type_crossing(&Ty::<TypeName>::Never, &ctx),
            Err(Uncrossable::Never)
        );
        // `never` inside another type is harmless.
        assert_eq!(
            type_crossing(&Ty::<TypeName>::List(Box::new(Ty::Never)), &ctx),
            Ok(())
        );
        assert_eq!(
            type_crossing(
                &Ty::<TypeName>::Union(Box::new([Ty::Never, Ty::Null])),
                &ctx
            ),
            Ok(())
        );
    }

    #[test]
    #[expect(deprecated, reason = "the rule needs no facts for these spelled types")]
    fn a_never_result_withholds_nothing_but_a_never_parameter_does() {
        let ctx = crate::normalize::NoFacts;
        let x = Name::new("x");
        assert_eq!(
            HostVerdict::of_signature([(&x, &Ty::<TypeName>::Int)], &Ty::Never, &ctx),
            HostVerdict::Crosses
        );
        assert_eq!(
            HostVerdict::of_signature([(&x, &Ty::<TypeName>::Never)], &Ty::Int, &ctx),
            HostVerdict::Withheld(Reason {
                param: Some(x.clone()),
                why: Uncrossable::Never,
            })
        );
        assert_eq!(
            HostVerdict::of_signature([], &map(Ty::Int), &ctx),
            HostVerdict::Withheld(Reason {
                param: None,
                why: Uncrossable::MapKey(map(Ty::Int)),
            })
        );
    }
}
