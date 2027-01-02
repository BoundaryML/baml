class RawArgs {
    items: string[],

    function new(own items: string[]) -> RawArgs {
        RawArgs { items: items }
    }

    function cursor(self) -> ArgCursor {
        ArgCursor { index: 0 }
    }

    function next(self, mut cursor: ArgCursor) -> ParsedArg? {
        let arg = self.peek(cursor);
        if (arg != null) {
            cursor.index += 1;
        }
        arg
    }

    function peek(self, cursor: ArgCursor) -> ParsedArg? {
        match (self.items.at(cursor.index)) {
            null => null,
            borrow inner: string => ParsedArg { inner: inner },
        }
    }

    function remaining(self, mut cursor: ArgCursor) -> string[] {
        let rest = self.items.slice(cursor.index, self.items.length());
        cursor.index = self.items.length();
        rest
    }
}

// A position in `RawArgs`. Arguments are read in place: slicing off
// each one would copy the rest every time, which is quadratic in an
// argv of thousands of file names.
class ArgCursor {
    mut index: int,
}

class ParsedArg {
    inner: string,

    function is_escape(self) -> bool {
        self.inner == "--"
    }

    function is_long(self) -> bool {
        self.inner.starts_with("--") && !self.is_escape()
    }

    function is_short(self) -> bool {
        self.inner.starts_with("-") && !self.inner.starts_with("--") && self.inner.length() > 1
    }

    function is_value(self) -> bool {
        !self.is_long() && !self.is_short() && !self.is_escape()
    }

    function to_long(self) -> LongFlag? {
        if (!self.is_long()) {
            return null;
        }
        let body = self.inner.slice(2, self.inner.length());
        match (body.index_of("=")) {
            null => LongFlag {
                name: body,
                value: null,
            },
            borrow at: int => {
                LongFlag {
                    name: body.slice(0, at),
                    value: body.slice(at + 1, body.length()),
                }
            },
        }
    }

    function to_short(self) -> ShortFlags? {
        if (!self.is_short()) {
            return null;
        }
        ShortFlags {
            chars: self.inner.slice(1, self.inner.length()).chars(),
            index: 0,
        }
    }
}

class LongFlag {
    name: string,
    value: string?,
}

class ShortFlags {
    chars: string[],
    mut index: int,

    function next_flag(mut self) -> string? {
        let flag = self.chars.at(self.index);
        if (flag != null) {
            self.index += 1;
        }
        flag
    }

    function next_value(mut self) -> string? {
        let rest = self.chars.slice(self.index, self.chars.length()).join("");
        self.index = self.chars.length();
        if (rest.is_empty()) {
            null
        } else {
            rest
        }
    }
}
