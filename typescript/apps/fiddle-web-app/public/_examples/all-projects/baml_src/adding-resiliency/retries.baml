// An example of a BAML client with a retry policy

// Retry policy


retry_policy MyPolicyName {
  max_retries 3
}

client<llm> MyClient {
  provider anthropic
  retry_policy MyPolicyName
  options {
    model "claude-3-sonnet-20240229"
    api_key env.ANTHROPIC_API_KEY
  }
}