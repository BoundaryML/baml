// Diagnose unsupported shorthand provider names and legacy retry policies.

// Removed: `retry_policy` block.
retry_policy LegacyRetry {
    max_retries 3
}

// Jinja prompt migrated to a backtick prompt.
function MigratedPrompt(input: string) -> string {
    client: ValidClient
    prompt: `Echo: ${input}`
}

// Structural role markers remain valid.
function LegacyRoleMarker(input: string) -> string {
    client: ValidClient
    prompt: `${role("system")}Be terse. ${input}`
}

// Removed: only a known "provider/model" prefix works as a client string.
function UnknownProviderPrefix(input: string) -> string {
    client: "aws-bedrock/anthropic.claude-3-haiku"
    prompt: `${input}`
}

// Removed: Azure has no shorthand, since a model name does not identify a
// deployment.
function AzureShorthand(input: string) -> string {
    client: "azure/gpt-4o"
    prompt: `${input}`
}

// Control: the new-world replacement compiles cleanly.
const ValidClient = openai.ResponsesClient.new(
    model = "gpt-4",
    api_key = "test-key",
);

function ValidFunction(input: string) -> string {
    client: ValidClient
    prompt: `Echo: ${input}`
}
