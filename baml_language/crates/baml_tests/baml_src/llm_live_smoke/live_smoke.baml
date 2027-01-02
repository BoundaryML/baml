// Live provider smoke tests — the opt-in `::live::` group.
//
// These are the ONLY tests in this corpus that touch the network. They are
// excluded by the `offline` profile that a bare `baml-cli test` (and CI) runs,
// and selected only by `--profile live`; see ../baml.toml. Run them with:
//
//   cd /Users/aaron/projects/baml
//   infisical run -- baml_language/target/debug/baml-cli test \
//       --project-dir baml_language/crates/baml_tests/baml_src --profile live
//
// Two independent gates, both deliberate:
//   1. the profile — `-x "::live::"` prunes this testset subtree *before* its
//      body runs (baml_std/testing/registry.baml:644-659), so an offline run
//      never reads env and never constructs a request;
//   2. registration — each leaf is registered only when its provider's key is
//      present, so `--profile live` without a key silently runs fewer tests
//      instead of failing. There is no "skipped" outcome in this runner
//      (Outcome = pass | fail | error), hence the `log.warn` (visible with
//      `--logs warn`).
//
// `with testing.Sequential()` matters: the default testset runner spawns every
// child at once (registry.baml:483-492), which fires all providers concurrently
// and trips rate limits.
//
// The always-registered `preconditions` leaf keeps a keyless `--profile live`
// from selecting nothing.
//
// Model ids are live-verified as of 2026-08-12; `claude-3-5-haiku-latest` and
// `gemini-2.0-flash` both 404 now. Keep them current when this file is touched.
//
// Per the corpus convention, every case body is a top-level `function` and the
// `test` block only asserts (test-block local-boxing VM bug).

function LiveSmokeOpenAi_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "LiveSmokeOpenAi",
        target_function: LiveSmokeOpenAi,
        args: { "question": question },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Reply with exactly one word.
        ${question}
    `,
    }
}

function LiveSmokeOpenAi(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    LiveSmokeOpenAi_spec(question = question).call(client = own client, on_event = own on_event)
}

function LiveSmokeAnthropic_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "LiveSmokeAnthropic",
        target_function: LiveSmokeAnthropic,
        args: { "question": question },
        default_client: anthropic.Client.new(model = "claude-haiku-4-5"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Reply with exactly one word.
        ${question}
    `,
    }
}

function LiveSmokeAnthropic(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    LiveSmokeAnthropic_spec(question = question).call(client = own client, on_event = own on_event)
}

function LiveSmokeGoogle_spec(question: string) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "LiveSmokeGoogle",
        target_function: LiveSmokeGoogle,
        args: { "question": question },
        default_client: google.GeminiClient.new(model = "gemini-2.5-flash"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        Reply with exactly one word.
        ${question}
    `,
    }
}

function LiveSmokeGoogle(question: string, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> string {
    LiveSmokeGoogle_spec(question = question).call(client = own client, on_event = own on_event)
}

class LiveSmokeColor {
    color: string,
}

// A 16x16 solid red PNG. The answer can only be right if the model received
// the pixels: before claude-code sent media on stdin, it saw a placeholder.
function LiveSmokeClaudeCodeImage_spec(picture: image) -> ai.FunctionSpec<LiveSmokeColor> {
    ai.FunctionSpec<LiveSmokeColor> {
        spec_name: "LiveSmokeClaudeCodeImage",
        target_function: LiveSmokeClaudeCodeImage,
        args: { "picture": picture.clone() },
        default_client: claude_code.ClaudeCodeClient.new(model = "haiku"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        What is the dominant color of this image? Answer with one lowercase word.
        ${picture}
    `,
    }
}

function LiveSmokeClaudeCodeImage(picture: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> LiveSmokeColor {
    LiveSmokeClaudeCodeImage_spec(picture = picture).call(client = own client, on_event = own on_event)
}

// Codex model ids change too often to pin one here, so this leaves the model
// to the local Codex configuration.
global LiveSmokeCodexClient = codex.CodexClient.new();

function LiveSmokeCodexImage_spec(picture: image) -> ai.FunctionSpec<LiveSmokeColor> {
    ai.FunctionSpec<LiveSmokeColor> {
        spec_name: "LiveSmokeCodexImage",
        target_function: LiveSmokeCodexImage,
        args: { "picture": picture.clone() },
        default_client: codex.CodexClient.new(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        What is the dominant color of this image? Answer with one lowercase word.
        ${picture}
    `,
    }
}

function LiveSmokeCodexImage(picture: image, own client: ai.Client? = null, own on_event: ((ai.events.Event) -> void)? = null) -> LiveSmokeColor {
    LiveSmokeCodexImage_spec(picture = picture).call(client = own client, on_event = own on_event)
}

// Deliberately weak assertions: these prove the wire path (auth, request shape,
// response parse) works against the real endpoint, not what the model says.
function live_openai_answers() -> bool {
    LiveSmokeOpenAi("Say pong.").trim().length() > 0
}

function live_anthropic_answers() -> bool {
    LiveSmokeAnthropic("Say pong.").trim().length() > 0
}

function live_google_answers() -> bool {
    LiveSmokeGoogle("Say pong.").trim().length() > 0
}

// The one content assertion here: the color is the proof the image arrived.
function live_claude_code_sees_image() -> bool {
    own red = baml.media.Image.from_base64(
        "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAFklEQVR42mP4z8BAEmIY1TCqYfhqAACQ+f8B8u7oVwAAAABJRU5ErkJggg==",
        "image/png",
    );
    LiveSmokeClaudeCodeImage(red).color.to_lower_case().includes("red")
}

function live_codex_sees_image() -> bool {
    own red = baml.media.Image.from_base64(
        "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAFklEQVR42mP4z8BAEmIY1TCqYfhqAACQ+f8B8u7oVwAAAABJRU5ErkJggg==",
        "image/png",
    );
    LiveSmokeCodexImage(red).color.to_lower_case().includes("red")
}

// The Claude Code client authenticates through the local `claude` CLI, not an
// API key, so its gate is whether that CLI runs.
function claude_cli_available() -> bool {
    own out = baml.sys.run("claude", args = ["--version"], capture_output = true) catch_all (e) {
        _ => {
            return false;
        },
    };
    out.exit_code == 0
}

// Like `claude`, the Codex client authenticates through its local CLI.
function codex_cli_available() -> bool {
    own out = baml.sys.run("codex", args = ["--version"], capture_output = true) catch_all (e) {
        _ => {
            return false;
        },
    };
    out.exit_code == 0
}

testset "live" with testing.Sequential() {
    // Always registered: guarantees a non-empty selection for `--profile live`.
    test "preconditions" {
        assert.is_true(true)
    }

    if (baml.env.get("OPENAI_API_KEY") != null) {
        test "openai" {
            assert.is_true(live_openai_answers())
        }
    } else {
        log.warn("live::openai not registered: OPENAI_API_KEY is unset")
    }

    if (baml.env.get("ANTHROPIC_API_KEY") != null) {
        test "anthropic" {
            assert.is_true(live_anthropic_answers())
        }
    } else {
        log.warn("live::anthropic not registered: ANTHROPIC_API_KEY is unset")
    }

    if (baml.env.get("GOOGLE_API_KEY") != null) {
        test "google" {
            assert.is_true(live_google_answers())
        }
    } else {
        log.warn("live::google not registered: GOOGLE_API_KEY is unset")
    }

    if (claude_cli_available()) {
        test "claude_code_image" {
            assert.is_true(live_claude_code_sees_image())
        }
    } else {
        log.warn("live::claude_code_image not registered: the `claude` CLI is not on PATH")
    }

    if (codex_cli_available()) {
        test "codex_image" {
            assert.is_true(live_codex_sees_image())
        }
    } else {
        log.warn("live::codex_image not registered: the `codex` CLI is not on PATH")
    }
}
