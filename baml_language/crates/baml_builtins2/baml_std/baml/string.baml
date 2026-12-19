class String {
    function from<T>(value: T) -> string throws never {
        value.to_string()
    }

    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = heap.string_len(copy _1);
                return;
            }
        `
    }

    function char_count(self) -> int throws never {
        self.length()
    }

    function is_empty(self) -> bool throws never {
        self.byte_length() == 0
    }

    //baml:trust_me_bro
    function byte_length(self) -> int throws never {
        `
            bb0: {
                _0 = heap.string_byte_len(copy _1);
                return;
            }
        `
    }

    rust "std_core" function to_lower_case(self) -> string throws never

    rust "std_core" function to_upper_case(self) -> string throws never

    rust "std_core" function trim(self) -> string throws never

    rust "std_core" function trim_start(self) -> string throws never

    rust "std_core" function trim_end(self) -> string throws never

    rust "std_core" function includes(self, search: string) -> bool throws never

    rust "std_core" function starts_with(self, prefix: string) -> bool throws never

    rust "std_core" function ends_with(self, suffix: string) -> bool throws never

    rust "std_core" function split(self, delimiter: string) -> string[] throws never

    //baml:trust_me_bro
    function chars(self) -> string[] throws never {
        `
            bb0: {
                _0 = heap.string_chars(copy _1);
                return;
            }
        `
    }

    rust "std_core" function lines(self) -> string[] throws never

    //baml:trust_me_bro
    function slice(self, start: int, end: int) -> string throws never {
        `
            bb0: {
                _0 = heap.string_slice(copy _1, copy _2, copy _3);
                return;
            }
        `
    }

    function replace(self, search: string | root.regex.Regex, replacement: string) -> string
        throws never
    {
        root.regex._replace(self._as_string(), search, replacement, false)
    }

    rust "std_core" function index_of(self, search: string) -> int? throws never

    rust "std_core" function last_index_of(self, search: string) -> int? throws never

    function at(self, index: int) -> string? throws never {
        let len = self.length();
        let i = if (index < 0) { len + index } else { index };
        if (i < 0 || i >= len) {
            null
        } else {
            self.slice(i, i + 1)
        }
    }

    rust "std_core" function code_point_at(self, index: int) -> int? throws never

    function repeat(self, count: int) -> string throws never {
        if (count <= 0 || self.byte_length() == 0) {
            return "";
        }
        let result = "";
        let chunk = self._as_string();
        let remaining = count;
        while (remaining > 0) {
            if (remaining % 2 == 1) {
                result = result + chunk;
            }
            remaining = remaining / 2;
            if (remaining > 0) {
                chunk = chunk + chunk;
            }
        }
        result
    }

    function replace_all(self, search: string | root.regex.Regex, replacement: string) -> string
        throws never
    {
        root.regex._replace(self._as_string(), search, replacement, true)
    }

    function _as_string(self) -> string throws never {
        self.slice(0, self.length())
    }

    rust "std_core" function _replace_literal(self, search: string, replacement: string) -> string
        throws never

    rust "std_core" function _replace_all_literal(
        self,
        search: string,
        replacement: string,
    ) -> string throws never

    rust "std_core" function is_numeric(self) -> bool throws never

    rust "std_core" function is_alphabetic(self) -> bool throws never

    rust "std_core" function is_alphanumeric(self) -> bool throws never

    rust "std_core" function is_uppercase(self) -> bool throws never

    rust "std_core" function is_lowercase(self) -> bool throws never

    rust "std_core" function is_whitespace(self) -> bool throws never

    rust "std_core" function is_control(self) -> bool throws never

    rust "std_core" function is_graphic(self) -> bool throws never

    rust "std_core" function is_ascii(self) -> bool throws never

    rust "std_core" function is_ascii_numeric(self) -> bool throws never

    rust "std_core" function is_ascii_alphabetic(self) -> bool throws never

    rust "std_core" function is_ascii_alphanumeric(self) -> bool throws never

    rust "std_core" function is_ascii_uppercase(self) -> bool throws never

    rust "std_core" function is_ascii_lowercase(self) -> bool throws never

    rust "std_core" function is_ascii_whitespace(self) -> bool throws never

    rust "std_core" function is_ascii_control(self) -> bool throws never

    rust "std_core" function is_ascii_graphic(self) -> bool throws never

    rust "std_core" function is_ascii_hex(self) -> bool throws never

    //baml:trust_me_bro
    function to_utf8(self) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.string_to_utf8(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function from_utf8(utf8: uint8array) -> string throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call string_from_utf8(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    rust "std_core" function to_code_points(self) -> int[] throws never

    rust "std_core" function from_code_points(unicode: int[]) -> string
        throws root.errors.InvalidArgument
}

implement root.ops.Add<string> for string {
    type Output = string;

    function add(self, rhs: string) -> string throws never {
        `${self}${rhs}`
    }
}
