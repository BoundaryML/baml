use borsh::{BorshDeserialize, BorshSerialize};

/// Language interfaces with a shared native implementation when no explicit
/// implementation applies. The declaring interface's identity grants this
/// capability; a method's spelling alone never does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
#[repr(u8)]
pub enum StructuralInterface {
    ToString,
    ToJson,
    FromJson,
    Equals,
    Compare,
}

impl StructuralInterface {
    pub const fn is_conditional(self) -> bool {
        matches!(self, Self::Compare)
    }

    /// `(method_name, native_function_name)` pairs provided by this structural
    /// interface when no explicit implementation applies.
    pub const fn native_methods(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::ToString => &[("to_string", "_to_string_default")],
            Self::ToJson => &[("to_json", "_to_json_default")],
            Self::FromJson => &[("from_json", "_from_json_structural_default")],
            Self::Equals => &[
                ("eq", "_equals_structural_default"),
                ("hash", "_hash_structural_default"),
            ],
            Self::Compare => &[("cmp", "_compare_structural_default")],
        }
    }

    pub fn native_function_for(self, method: &str) -> Option<&'static str> {
        self.native_methods()
            .iter()
            .find_map(|&(m, f)| (m == method).then_some(f))
    }

    pub const fn primary_method(self) -> &'static str {
        self.native_methods()[0].0
    }

    pub const fn native_function(self) -> &'static str {
        self.native_methods()[0].1
    }

    pub const fn native_type_arg_count(self) -> usize {
        match self {
            Self::Equals | Self::Compare => 0,
            Self::ToString | Self::ToJson | Self::FromJson => 1,
        }
    }
}
