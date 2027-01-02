/// A single frame in a call stack, identifying a source location.
class StackFrame {
    file: string,
    line: int,
    function_name: string,
}

/// A captured call stack, consisting of one or more `StackFrame` entries.
class StackTrace {
    frames: StackFrame[],

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl()
        }
    }

    //baml:trust_me_bro
    function _to_string_impl(self) -> string throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call stack_trace_to_string(borrow _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }
}
