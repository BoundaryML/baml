// B-627 — `ai.Prompt` readable accessors.
//
// `ai.Prompt` (returned by `ai.FunctionSpec.prompt()` and the `prompt` tag) is a
// `rust class`. Before B-627 it had no way to read the rendered
// prompt from BAML — `.text()`/`.messages()` didn't exist and `to_string`
// leaked the Rust `Debug` of the opaque handle. These tests pin the new
// accessors and the readable `to_string`.
//
// Helpers use a `paa_` prefix to ensure unique names across the shared
// compile (function locals aren't boxed by the VM, unlike test-block locals).

// ─── shared assembly ──────────────────────────────────────────────────────────

// A `prompt` body with `${role(...)}` markers, assembled against a hand-built
// `Context` — the shared fixture every accessor test evaluates against.
function paa_render_ast() -> ai.Prompt {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "system", allowed_roles: ["system", "user"] }
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) }
    own render = prompt`${role("system")}You are helpful.${role("user")}Hi World!`
    render(ctx)
}

// ─── .text() ──────────────────────────────────────────────────────────────────

function paa_text_fn() -> string {
    paa_render_ast().text()
}

test "text_renders_role_headed_prompt" {
    assert.equal(paa_text_fn(), "[system]\nYou are helpful.\n\n[user]\nHi World!")
}

// ─── to_string (via the `baml.ToString` override) ─────────────────────────────

// `string.from` routes through the `baml.ToString` override.
function paa_to_string_fn() -> string {
    string.from(paa_render_ast())
}

test "to_string_is_readable_not_rust_debug" {
    assert.equal(paa_to_string_fn(), "[system]\nYou are helpful.\n\n[user]\nHi World!")
    // The bug: `to_string` used to leak the opaque handle's Rust `Debug`
    // (`Prompt { _data: <rust_data> }`, `Adt(...)`, `String(...)`). Must not.
    assert.is_true(paa_to_string_fn().includes("Adt(") == false)
    assert.is_true(paa_to_string_fn().includes("String(") == false)
    assert.is_true(paa_to_string_fn().includes("$rust_type") == false)
    assert.is_true(paa_to_string_fn().includes("_data") == false)
    assert.is_true(paa_to_string_fn().includes("rust_data") == false)
}

// ─── .messages() ──────────────────────────────────────────────────────────────

// Fold the structured messages back into a string so the assertion needs no
// nested-value inspection: `role=content` per message, `;`-separated.
function paa_fold_messages_fn() -> string {
    own out = ""
    for (borrow m in paa_render_ast().messages()) {
        out += m.role + "=" + m.content + ";"
    }
    out
}

test "messages_expose_role_and_content" {
    assert.equal(paa_fold_messages_fn(), "system=You are helpful.;user=Hi World!;")
}

// The element type is the new `ai.PromptMessage` class — pinned by this
// helper's declared return type type-checking.
function paa_single_message_fn() -> ai.PromptMessage[] {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "system", allowed_roles: ["system"] }
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) }
    own render = prompt`Just a system prompt.`
    render(ctx).messages()
}

test "messages_yields_promptmessage_instances" {
    assert.equal(paa_single_message_fn().length(), 1)
    assert.equal(paa_single_message_fn()[0].content, "Just a system prompt.")
}

// ── Ported from tests/promptast_accessors.rs ────────────────────────────────

// `ai.Role.metadata` is the per-message channel providers read for directives
// like Anthropic `cache_control`. `collect_structured_messages` used to drop
// it; it must reach `ai.PromptMessage.metadata` intact, and a message that
// carried none must read as an empty map (never null).
function pa_message_metadata_survives_assembly() -> json {
    own cc = ai.ContextClient { name: "c", provider: "anthropic", default_role: "user", allowed_roles: ["system", "user"] };
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
    own cached = ai.Role { name: "system", metadata: { "cache_control": { "type": "ephemeral" } } };
    own render = prompt`${cached}Long shared preamble.${role("user")}Hi World!`;
    own out: json[] = [];
    for (borrow m in render(ctx).messages()) {
        out.push({ "role": m.role, "metadata": baml.json.from(m.metadata) })
    }
    out
}

test "message_metadata_survives_prompt_assembly" {
    own expected: json = [
        { "role": "system", "metadata": { "cache_control": { "type": "ephemeral" } } },
        { "role": "user", "metadata": {} },
    ];
    assert.equal(pa_message_metadata_survives_assembly(), expected)
}

// Every message keeps its own role's metadata, not just the first one's.
function pa_each_role_keeps_its_metadata() -> json {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "user", allowed_roles: ["system", "user"] };
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
    own system = ai.Role { name: "system", metadata: { "cache_control": { "type": "ephemeral" } } };
    own user = ai.Role { name: "user", metadata: { "priority": 3 } };
    own render = prompt`${system}Rules${user}Hello`;
    own out: json[] = [];
    for (borrow m in render(ctx).messages()) {
        out.push({ "role": m.role, "metadata": baml.json.from(m.metadata) })
    }
    out
}

test "each_role_keeps_its_metadata" {
    own expected: json = [
        { "role": "system", "metadata": { "cache_control": { "type": "ephemeral" } } },
        { "role": "user", "metadata": { "priority": 3 } },
    ];
    assert.equal(pa_each_role_keeps_its_metadata(), expected)
}

// Every media kind interpolated into a prompt must survive as its own
// structural part, interleaved with the surrounding text runs.
function pa_message_parts_preserve_media() -> string {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "user", allowed_roles: ["user"] };
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
    own img = image.from_url("https://example.com/photo.png", "image/png");
    own sound = audio.from_url("https://example.com/sound.mp3", "audio/mpeg");
    own movie = video.from_url("https://example.com/movie.mp4", "video/mp4");
    own document = pdf.from_url("https://example.com/document.pdf", "application/pdf");
    own render = prompt`before:${img}:${sound}:${movie}:${document}:after`;
    own kinds: string[] = [];
    for (borrow part in render(ctx).messages()[0].parts) {
        match (part) {
            borrow text: string => kinds.push(`text=${text}`),
            borrow image: baml.media.Image => kinds.push(`image=${image.url() ?? ""}`),
            borrow audio: baml.media.Audio => kinds.push(`audio=${audio.url() ?? ""}`),
            borrow video: baml.media.Video => kinds.push(`video=${video.url() ?? ""}`),
            borrow pdf: baml.media.Pdf => kinds.push(`pdf=${pdf.url() ?? ""}`),
            borrow delimiter: ai.CacheDelimiter => kinds.push(`cache=${baml.json.stringify(delimiter.args)}`),
        }
    }
    kinds.join("|")
}

test "message_parts_preserve_all_media_structurally" {
    assert.equal(
        pa_message_parts_preserve_media(),
        "text=before:|image=https://example.com/photo.png|text=:|audio=https://example.com/sound.mp3|text=:|video=https://example.com/movie.mp4|text=:|pdf=https://example.com/document.pdf|text=:after",
    )
}

// ─── cache delimiters ─────────────────────────────────────────────────────────

// An interpolated `ai.CacheDelimiter` is its own structural part, at the position it was
// written and nowhere else, carrying `args` as written. It holds no text: the
// readable projections are those of the same prompt without it.
function pa_cache_delimiter_parts() -> json {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "user", allowed_roles: ["system", "user"] };
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
    own img = image.from_url("https://example.com/photo.png", "image/png");
    own render = prompt`${role("system")}
        Be terse.
        ${role("user")}
        before ${img} after
        ${ai.CacheDelimiter { args: { "type": "default", "ttl": "1h" } }}
        question
    `;
    own out: json[] = [];
    for (borrow message in render(ctx).messages()) {
        own parts: json[] = [];
        for (borrow part in message.parts) {
            match (part) {
                borrow text: string => parts.push({ "text": text }),
                borrow delimiter: ai.CacheDelimiter => parts.push({ "cache": delimiter.args.clone() }),
                _ => parts.push("media"),
            }
        }
        out.push({ "role": message.role, "parts": parts });
    }
    out
}

test "cache_delimiter_is_a_part_where_it_was_written" {
    own expected: json = [
        { "role": "system", "parts": [{ "text": "Be terse." }] },
        {
            "role": "user",
            "parts": [
                { "text": "before" },
                "media",
                { "text": "after\n        " },
                { "cache": { "type": "default", "ttl": "1h" } },
                { "text": "\n        question" },
            ],
        },
    ];
    assert.equal(pa_cache_delimiter_parts(), expected)
}

function pa_cache_delimiter_text() -> string {
    own cc = ai.ContextClient { name: "c", provider: "openai", default_role: "user", allowed_roles: ["user"] };
    own ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
    own marked = prompt`${role("user")}stable ${ai.CacheDelimiter { args: { "type": "default" } }}variable ${ai.CacheDelimiter { args: { "type": "default" } }}`;
    own plain = prompt`${role("user")}stable variable `;
    [
        marked(ctx).text(),
        (marked(ctx).text() == plain(ctx).text()).to_string(),
        marked(ctx).messages()[0].content,
        marked(ctx).messages()[0].parts.length().to_string(),
    ].join("|")
}

// A trailing delimiter does not shield the text before it from the message's
// edge trim, and the readable text never mentions a delimiter.
test "cache_delimiter_holds_no_text" {
    assert.equal(pa_cache_delimiter_text(), "[user]\nstable variable|true|stable variable|4")
}
