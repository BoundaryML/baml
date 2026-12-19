interface ToString {
    function to_string(self) -> string throws never {
        root._to_string_default(self)
    }
}

implement root.ToString for reflect.Type {
    function to_string(self) -> string throws never {
        self._to_string_impl()
    }
}

implement root.ToString for reflect.Class {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Enum {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Union {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Literal {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Array {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Map {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Interface {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Primitive {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Function {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

implement root.ToString for reflect.Tuple {
    function to_string(self) -> string throws never {
        self.as_type()._to_string_impl()
    }
}

//baml:dispatches to_string
//baml:trust_me_bro
function _to_string_default<T>(value: T) -> string throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call to_string_default(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

//baml:trust_me_bro
function _to_string_primitive(value: int | float | bool | null) -> string throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call to_string_primitive(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

//baml:trust_me_bro
function _cleanup_begin(value: unknown) -> bool throws never {
    `
        bb0: {
            _0 = heap.cleanup_begin(copy _1);
            return;
        }
    `
}

interface ToJson {
    function to_json(self) -> root.json.json throws root.json.SerializationError {
        root._to_json_default(self)
    }
}

//baml:dispatches to_json
//baml:trust_me_bro
function _to_json_default<T>(value: T) -> root.json.json throws root.json.SerializationError {
    `
        bb0: {
            _0 = do_not_use_heap_call to_json_default(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

interface FromJson {
    function from_json(j: root.json.json) -> Self throws root.json.DecodeError;
}

interface FromLlmOutput {
    type Shape;

    function from_llm_output(shape: Self.Shape) -> Self throws root.json.DecodeError;
}

//baml:dispatches from_json
//baml:trust_me_bro
function _from_json_structural_default<T>(j: root.json.json) -> T throws root.json.DecodeError {
    `
        let _2: type;
        bb0: {
            _2 = load_type(T);
            _0 = do_not_use_heap_call from_json_structural_default<copy _2>(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

//baml:dispatches eq neq
//baml:trust_me_bro
function _equals_structural_default(a: unknown, b: unknown) -> bool throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call equals_structural_default(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

//baml:dispatches cmp
//baml:trust_me_bro
function _compare_structural_default(a: unknown, b: unknown) -> root.ops.Ordering throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call compare_structural_default(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}
