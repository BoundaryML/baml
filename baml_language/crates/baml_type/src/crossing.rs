//! How an instance of a class crosses the host boundary.

use baml_base::{ConcreteMediaKind, LangItem, LangRoots, lang_item};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::DeclName;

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
    Media(ConcreteMediaKind),
    /// A rendered `ai.Prompt`, carried by its own wire arm.
    Prompt,
    /// A host's own value (`baml.host.Value`), as the host's reference to
    /// it: the host that sent it resolves it back to its own object, and
    /// the program holds it but never looks into it.
    HostValue,
}

impl ClassCrossing {
    /// The crossing of the class `head`: a standard-library class with a
    /// rule of its own ([`BoundaryClass`], a media wrapper) crosses by that
    /// rule; any other rust class (`is_rust`) as a reference to the engine's
    /// instance, since no host can read or build its state; any other class
    /// by its fields.
    pub fn of_declaration(lang: LangRoots, head: &DeclName, is_rust: bool) -> Self {
        let is = |item: LangItem| DeclName::of_lang_item(lang, item).as_ref() == Some(head);
        if let Some(kind) = ConcreteMediaKind::ALL
            .into_iter()
            .find(|kind| is(kind.wrapper_class()))
        {
            return Self::Media(kind);
        }
        if let Some(class) = BoundaryClass::ALL.into_iter().find(|class| is(class.item())) {
            return class.crossing();
        }
        if is_rust { Self::Opaque } else { Self::Fields }
    }

    /// Whether the class's state is the runtime's own: a rust class
    /// (which crosses by reference or by a form of its own) or a capability
    /// such as `reflect.Package`. Such a class has no JSON form, hashes only
    /// through an explicit implementation, and no structural builder (a
    /// decoder, a parser, reflection) makes one. A stream, a function spec
    /// and a media value keep the structural reading their fields give them.
    #[must_use]
    pub const fn runtime_owned(self) -> bool {
        match self {
            Self::Opaque | Self::Prompt | Self::HostValue => true,
            Self::Fields | Self::Stream | Self::FunctionSpec | Self::Media(_) => false,
        }
    }

    /// Whether a host may build an instance from its fields.
    pub const fn host_builds(self) -> bool {
        match self {
            Self::Fields => true,
            Self::Opaque
            | Self::Stream
            | Self::FunctionSpec
            | Self::Media(_)
            | Self::Prompt
            | Self::HostValue => false,
        }
    }
}

/// The standard-library classes whose crossing is their own rather than
/// their fields', by identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundaryClass {
    /// `ai.stream.Stream`.
    Stream,
    /// `ai.FunctionSpec`.
    FunctionSpec,
    /// `reflect.Package`.
    Package,
    /// `ai.Prompt`, a rust class.
    Prompt,
    /// `baml.host.Value`, a rust class.
    HostValue,
}

impl BoundaryClass {
    /// Every class with a rule of its own.
    pub const ALL: [Self; 5] = [
        Self::Stream,
        Self::FunctionSpec,
        Self::Package,
        Self::Prompt,
        Self::HostValue,
    ];

    /// The class, by identity.
    pub const fn item(self) -> LangItem {
        match self {
            Self::Stream => lang_item!(Ai: stream.Stream),
            Self::FunctionSpec => lang_item!(Ai: FunctionSpec),
            Self::Package => lang_item!(Reflect: Package),
            Self::Prompt => lang_item!(Ai: Prompt),
            Self::HostValue => lang_item!(Baml: host.Value),
        }
    }

    /// How an instance of the class crosses.
    pub const fn crossing(self) -> ClassCrossing {
        match self {
            Self::Stream => ClassCrossing::Stream,
            Self::FunctionSpec => ClassCrossing::FunctionSpec,
            Self::Package => ClassCrossing::Opaque,
            Self::Prompt => ClassCrossing::Prompt,
            Self::HostValue => ClassCrossing::HostValue,
        }
    }
}
