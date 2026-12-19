rust "std_sap" class _ParseCache<T> {
    //baml:dispatches from_json from_llm_output
    //rust:allow_object_writes
    //rust:async
    rust function _parse_final(self, json: string) -> T throws root.errors.LlmClient

    //baml:dispatches from_json from_llm_output
    //rust:allow_object_writes
    //rust:async
    rust function _parse_partial(self, json: string) -> T | _NoYield throws root.errors.LlmClient
}

class _NoYield {}

class _Rejected {
    message: string,

    function _build<T extends root.FromLlmOutput>(shape: T.Shape) -> T | _Rejected throws never {
        T.from_llm_output(shape) catch (e) {
            root.json.DecodeError => _Rejected { message: e.message },
        }
    }
}

//rust:allow_object_writes
rust "std_sap" function _new_parse_cache<T>() -> _ParseCache<T> throws root.errors.ParseError

//rust:allow_object_writes
rust "std_sap" function _reads_shapes<T>() -> bool throws never

function parse<T>(text: string) -> T throws root.errors.ParseError {
    let cache = _new_parse_cache<T>();
    cache._parse_final(text) catch (_) {
        root.errors.LlmClient { message } => {
            throw root.errors.ParseError { message: message };
        },
    }
}

function parse_type(t: reflect.Type, text: string) -> unknown throws root.errors.ParseError {
    let type T = t;
    parse<T>(text)
}

//baml:dispatches from_json from_llm_output
//rust:allow_object_writes
//rust:async
rust "std_sap" function coerce<T>(value: root.json.json) -> T throws root.errors.ParseError
