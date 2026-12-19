class Context {
    error: unknown,
    stack_trace: StackTrace,
    cause: Context?,

    function root_cause(self) -> Context throws never {
        match (self.cause) {
            null => self,
            let c: Context => c.root_cause(),
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl()
        }
    }

    //baml:trust_me_bro
    function _to_string_impl(self) -> string throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call error_context_to_string(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }
}
