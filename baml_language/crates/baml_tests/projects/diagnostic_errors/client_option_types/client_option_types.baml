// Diagnose legacy retry policies.

// Removed: `retry_policy` block.
retry_policy LegacyRetry {
    max_retries 3
}

// Control: the new-world replacement compiles cleanly.
const ValidClient = openai.ResponsesClient.new(
    model = "gpt-4",
    api_key = "test-key",
);
