/// Universal wrapper for errors that do not implement a known capability channel.
class UnknownError {
    data: unknown,
    message: string[],

    /// Preserve a known `T`, recover a wrapped `T`, pass an existing
    /// `UnknownError` through, or wrap an otherwise unknown value.
    function from<T>(data: unknown) -> T | UnknownError throws never {
        match (data) {
            own value: T => {
                UnknownError._preserve_context(data, value);
                value
            },
            own UnknownError { data: inner: T } => {
                UnknownError._preserve_context(data, inner);
                inner
            },
            own error: UnknownError => {
                UnknownError._preserve_context(data, error);
                error
            },
            _ => {
                own error = UnknownError {
                    data: data,
                    message: [],
                };
                UnknownError._preserve_context(data, error);
                error
            },
        }
    }

    /// As with `from`, but append a breadcrumb while the value remains
    /// unknown.
    function with_message<T>(data: unknown, message: string) -> T | UnknownError throws never {
        match (data) {
            own value: T => {
                UnknownError._preserve_context(data, value);
                value
            },
            own UnknownError { data: inner: T } => {
                UnknownError._preserve_context(data, inner);
                inner
            },
            own error: UnknownError => {
                error.message = error.message.concat([message]);
                UnknownError._preserve_context(data, error);
                error
            },
            _ => {
                own error = UnknownError {
                    data: data,
                    message: [message],
                };
                UnknownError._preserve_context(data, error);
                error
            },
        }
    }

    //baml:trust_me_bro
    function _preserve_context(source: unknown, target: unknown) -> null throws never {
        `
            bb0: {
                _0 = heap.preserve_error_context(copy _1, copy _2);
                return;
            }
        `
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            own detail = self.data.to_string();
            if (self.message.length() == 0) {
                `UnknownError: ${detail}`
            } else {
                `UnknownError: ${self.message.join(": ")}: ${detail}`
            }
        }
    }
}
