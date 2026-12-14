// The program of `e2e_json_decode_generic_omit_nulls_and_structural_hooks` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
class Inner {
    n: int,
    note: string?,

    @@json.omit_nulls
}

class Wrapper {
    inner: Inner,
    extra: int,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            // Exercises `baml._to_json_default` without infinite recursion while
            // still honoring nested fields (and `Inner`'s `@@json.omit_nulls`).
            let base = baml._to_json_default(self);
            base
        }
    }

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            // Exercises `baml._from_json_structural_default<Wrapper>` without infinite recursion!
            let decoded: Wrapper = baml._from_json_structural_default<Wrapper>(j);
            Wrapper { inner: decoded.inner, extra: decoded.extra + 1 }
        }
    }
}

function main_test() -> string throws baml.json.DecodeError | baml.json.ParseError | baml.json.SerializationError {
    // 1. Generic `baml.json.decode<Wrapper>` materializing Constant::GenericFunction type_args.
    let w: Wrapper = baml.json.decode<Wrapper>(`{"inner":{"n":41,"note":null},"extra":9}`);
    // 2. Serialize back via custom `ToJson` -> `baml._to_json_default` -> `Inner` omits null `note`!
    let json_text = baml.json.stringify(w);
    `${w.inner.n}|${w.extra}|${json_text}`
}
