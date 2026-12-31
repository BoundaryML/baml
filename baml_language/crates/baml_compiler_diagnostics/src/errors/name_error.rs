use baml_base::Span;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NameError {
    DuplicateName {
        name: String,
        kind: &'static str,
        first: Span,
        first_path: String,
        second: Span,
        second_path: String,
    },

    DuplicateTestForFunction {
        test_name: String,
        function_name: String,
        first: Span,
        first_path: String,
        second: Span,
        second_path: String,
    },

    UnknownFunctionInTest {
        function_name: String,
        span: Span,
    },
}
