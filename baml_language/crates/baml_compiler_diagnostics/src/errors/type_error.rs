use baml_base::Span;

pub trait ErrorContext {
    type Ty;
    type Location;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpanContext;

impl ErrorContext for SpanContext {
    type Ty = String;
    type Location = Span;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeError<C: ErrorContext> {
    TypeMismatch {
        expected: C::Ty,
        found: C::Ty,
        location: C::Location,
        info_location: Option<C::Location>,
    },
    UnknownType { name: String, location: C::Location },
    UnknownVariable { name: String, location: C::Location },
    InvalidBinaryOp {
        op: String,
        lhs: C::Ty,
        rhs: C::Ty,
        location: C::Location,
    },
    InvalidUnaryOp {
        op: String,
        operand: C::Ty,
        location: C::Location,
    },
    ArgumentCountMismatch {
        expected: usize,
        found: usize,
        location: C::Location,
    },
    NotCallable { ty: C::Ty, location: C::Location },
    NoSuchField {
        ty: C::Ty,
        field: String,
        location: C::Location,
    },
    NotIndexable { ty: C::Ty, location: C::Location },
    NonExhaustiveMatch {
        scrutinee_type: C::Ty,
        missing_cases: Vec<String>,
        location: C::Location,
    },
    UnreachableArm { location: C::Location },
    UnreachableCatchArm { location: C::Location },
    UnknownEnumVariant {
        enum_name: String,
        variant_name: String,
        location: C::Location,
    },
    MissingReturnExpression {
        expected: C::Ty,
        location: C::Location,
    },
    NonExhaustiveCatch {
        unhandled_types: Vec<String>,
        location: C::Location,
    },
    InvalidMapKeyType { ty: C::Ty, location: C::Location },

    AliasCycle {
        cycle_path: String,
        location: C::Location,
    },
    ClassCycle {
        cycle_path: String,
        location: C::Location,
    },

    InvalidCatchBindingType {
        type_name: String,
        location: C::Location,
    },

    ThrowsContractViolation {
        extra_types: Vec<String>,
        location: C::Location,
    },
    ThrowsContractExtraneous {
        unused_types: Vec<String>,
        location: C::Location,
    },

    InstanceofRemoved { location: C::Location },
}
