class UnknownError {
    data: unknown,
    message: string[],

    function from<T>(data: unknown) -> T | UnknownError throws never {
        match (data) {
            let value: T => {
                UnknownError._preserve_context(data, value);
                value
            },
            UnknownError { data: let inner: T } => {
                UnknownError._preserve_context(data, inner);
                inner
            },
            let error: UnknownError => {
                UnknownError._preserve_context(data, error);
                error
            },
            _ => {
                let error = UnknownError {
                    data: data,
                    message: [],
                };
                UnknownError._preserve_context(data, error);
                error
            },
        }
    }

    function with_message<T>(data: unknown, message: string) -> T | UnknownError throws never {
        match (data) {
            let value: T => {
                UnknownError._preserve_context(data, value);
                value
            },
            UnknownError { data: let inner: T } => {
                UnknownError._preserve_context(data, inner);
                inner
            },
            let error: UnknownError => {
                error.message = error.message.concat([message]);
                UnknownError._preserve_context(data, error);
                error
            },
            _ => {
                let error = UnknownError {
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
            let detail = self.data.to_string();
            if (self.message.length() == 0) {
                `UnknownError: ${detail}`
            } else {
                `UnknownError: ${self.message.join(": ")}: ${detail}`
            }
        }
    }
}
