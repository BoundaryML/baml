class LlmTimeoutOptions {
    timeout: baml.time.Duration?,
    connect_timeout: baml.time.Duration?,

    first_token_timeout: baml.time.Duration?,

    stream_token_timeout: baml.time.Duration?,

    function _resolve(timeout: baml.time.Duration | LlmTimeoutOptions | null) -> LlmTimeoutOptions
        throws never
    {
        match (timeout) {
            let options: LlmTimeoutOptions => options,
            let total: baml.time.Duration => {
                LlmTimeoutOptions {
                    timeout: total,
                    connect_timeout: null,
                    first_token_timeout: null,
                    stream_token_timeout: null,
                }
            },
            null => {
                LlmTimeoutOptions {
                    timeout: null,
                    connect_timeout: null,
                    first_token_timeout: null,
                    stream_token_timeout: null,
                }
            },
        }
    }

    function _apply(self, request: baml.http.Request) -> baml.http.Request throws never {
        request.timeout = self.timeout;
        request.connect_timeout = self.connect_timeout;
        request
    }
}
