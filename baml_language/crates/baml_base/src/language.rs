use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum RustDirective {
    Async,
    ObjectWrites,
}

impl RustDirective {
    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct RustDirectives(u8);

impl RustDirectives {
    pub const NONE: Self = Self(0);

    #[must_use]
    pub const fn with(self, directive: RustDirective) -> Self {
        Self(self.0 | directive.bit())
    }

    pub const fn has(self, directive: RustDirective) -> bool {
        self.0 & directive.bit() != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributePosition {
    ClassField,
    InterfaceField,
    EnumVariant,
    Class,
    Enum,
    Interface,
    Function,
}

impl AttributePosition {
    pub const fn describe(self) -> &'static str {
        match self {
            Self::ClassField => "a class field",
            Self::InterfaceField => "an interface field",
            Self::EnumVariant => "an enum variant",
            Self::Class => "a class",
            Self::Enum => "an enum",
            Self::Interface => "an interface",
            Self::Function => "a function",
        }
    }
}
