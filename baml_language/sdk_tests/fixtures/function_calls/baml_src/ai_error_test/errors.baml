function ThrowInvalidResponse() -> never throws ai.errors.InvalidResponse {
    throw ai.errors.InvalidResponse {
        provider: "test-provider",
        message: "invalid provider envelope",
        raw_body: "not JSON",
        status_code: 200,
    }
}

function ThrowProviderError() -> never throws ai.errors.ProviderError {
    throw ai.errors.ProviderError {
        provider: "test-provider",
        message: "provider overloaded",
        error_type: "overloaded_error",
        error_code: "server_error",
        raw_body: `{"error":{"type":"overloaded_error"}}`,
        status_code: null,
    }
}
