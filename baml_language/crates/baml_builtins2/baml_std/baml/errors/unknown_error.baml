/// Universal wrapper for errors that do not implement a known capability channel.
class UnknownError {
    data: unknown,
    mut message: string[],

    /// Preserve a known `T`, recover a wrapped `T`, pass an existing
    /// `UnknownError` through, or wrap an otherwise unknown value.
    function from<T>(own data: unknown) -> T | UnknownError throws never {
        match (own data) {
            own value: T => {
                UnknownError._preserve_context(value, value);
                value
            },
            own err: UnknownError => {
                own is_t = match (err.data) {
                    borrow inner: T => {
                        UnknownError._preserve_context(err, inner);
                        true
                    },
                    _ => false,
                };
                if (is_t) {
                    own UnknownError { data, message: _ } = err;
                    match (own data) {
                        own v: T => v,
                        own other => UnknownError {
                            data: own other,
                            message: [],
                        },
                    }
                } else {
                    UnknownError._preserve_context(err, err);
                    err
                }
            },
            own other => {
                own error = UnknownError {
                    data: own other,
                    message: [],
                };
                UnknownError._preserve_context(error.data, error);
                error
            },
        }
    }

    /// As with `from`, but append a breadcrumb while the value remains
    /// unknown.
    function with_message<T>(own data: unknown, message: string) -> T | UnknownError throws never {
        match (own data) {
            own value: T => {
                UnknownError._preserve_context(value, value);
                value
            },
            own err: UnknownError => {
                own is_t = match (err.data) {
                    borrow inner: T => {
                        UnknownError._preserve_context(err, inner);
                        true
                    },
                    _ => false,
                };
                if (is_t) {
                    own UnknownError { data, message: _ } = err;
                    match (own data) {
                        own v: T => v,
                        own other => UnknownError {
                            data: own other,
                            message: [message],
                        },
                    }
                } else {
                    err.message.push(message);
                    UnknownError._preserve_context(err, err);
                    err
                }
            },
            own other => {
                own error = UnknownError {
                    data: own other,
                    message: [message],
                };
                UnknownError._preserve_context(error.data, error);
                error
            },
        }
    }

    //baml:trust_me_bro
    function _preserve_context(source: unknown, target: unknown) -> null throws never {
        `
            bb0: {
                _0 = heap.preserve_error_context(borrow _1, borrow _2);
                return;
            }
        `
    }

    implements root.Clone {
        function clone(self) -> Self throws never {
            own cloned_data: unknown = match (self.data) {
                borrow c: root.Clone => c.clone(),
                _ => self.data.to_string(),
            };
            UnknownError {
                data: own cloned_data,
                message: self.message.clone(),
            }
        }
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
