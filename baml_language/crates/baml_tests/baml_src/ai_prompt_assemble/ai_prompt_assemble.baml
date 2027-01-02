// Prompt assembly (`ai.internal.assemble_prompt`, `ai.internal.assemble_llm_prompt`)
// and `ai.Prompt` readable/structural accessors (`text`, `messages`, `to_string`).
//
// Exercises the complete prompt assembly surface without depending on
// `ai.internal.build_output_format` so the suite runs identically across VM,
// Native Cranelift, and WebAssembly.

// ─── shared helper tag and fixtures ───────────────────────────────────────────

//baml:tagged_string
function apa_prompt(
    body: (
        role: (name: string, metadata?: map<string, baml.json.json>) -> ai.Role throws never,
        cache: (args?: baml.json.json) -> ai.CacheDelimiter throws never,
    ) -> baml.TaggedString,
) -> ai.Prompt {
    own tagged = body(ai.internal.make_role, ai.internal.make_cache);
    ai.internal.assemble_prompt(tagged.parts, tagged.values)
}

class ApaPoint {
    x: int
    y: int
    implements baml.Clone {}
}

enum ApaCategory {
    SPORTS
    TECH
}

class ApaLabeled {
    tag: string
    implements baml.Clone {}
    implements baml.ToString {
        function to_string(self) -> string throws never {
            "LBL<" + self.tag + ">"
        }
    }
}

class ApaMediaBundle {
    picture: image
    sound: audio
    clip: video
    document: pdf
    implements baml.Clone {}
}

class ApaMediaEnvelope {
    primary: ApaMediaBundle
    gallery: ApaMediaBundle[]
    lookup: map<string, ApaMediaBundle>
}

class ApaLabeledMedia {
    label: ApaLabeled
    picture: image
}

class ApaRedactedMedia {
    picture: image
    implements baml.ToString {
        function to_string(self) -> string throws never {
            "REDACTED"
        }
    }
}

// ─── 1. .text(), to_string, .messages() ───────────────────────────────────────

function apa_role_headed() -> ai.Prompt {
    apa_prompt`${role("system")}You are helpful.${role("user")}Hi World!`
}

test "text_renders_role_headed_prompt" {
    assert.equal(apa_role_headed().text(), "[system]\nYou are helpful.\n\n[user]\nHi World!")
}

test "to_string_is_readable_not_rust_debug" {
    own rendered = string.from(apa_role_headed());
    assert.equal(rendered, "[system]\nYou are helpful.\n\n[user]\nHi World!");
    assert.is_true(!rendered.includes("Adt("));
    assert.is_true(!rendered.includes("String("));
    assert.is_true(!rendered.includes("$rust_type"));
    assert.is_true(!rendered.includes("_data"));
    assert.is_true(!rendered.includes("rust_data"))
}

function apa_fold_messages(p: ai.Prompt) -> string {
    own out = "";
    for (borrow m in p.messages()) {
        out += m.role + "=" + m.content + ";";
    }
    out
}

test "messages_expose_role_and_content" {
    assert.equal(apa_fold_messages(apa_role_headed()), "system=You are helpful.;user=Hi World!;")
}

function apa_roleless_messages() -> ai.PromptMessage[] {
    apa_prompt`Just a system prompt.`.messages()
}

test "roleless_prompt_keeps_empty_role_and_whitespace" {
    own msgs = apa_roleless_messages();
    assert.equal(msgs.length(), 1);
    assert.equal(msgs[0].role, "");
    assert.equal(msgs[0].content, "Just a system prompt.");
    assert.equal(apa_prompt`Just a system prompt.`.text(), "Just a system prompt.");

    own padded = apa_prompt`  keep spaces  `;
    assert.equal(padded.text(), "  keep spaces  ");
    assert.equal(padded.messages()[0].content, "  keep spaces  ")
}

test "empty_prompts_keep_single_empty_string_part" {
    own empty = ai.internal.assemble_prompt([""], []);
    assert.equal(empty.text(), "");
    assert.equal(empty.messages().length(), 1);
    assert.equal(empty.messages()[0].role, "");
    assert.equal(empty.messages()[0].parts.length(), 1);
    assert.equal(empty.messages()[0].parts[0], "");

    own blank_role = apa_prompt`${role("user")}   `;
    assert.equal(blank_role.text(), "[user]\n");
    assert.equal(blank_role.messages().length(), 1);
    assert.equal(blank_role.messages()[0].role, "user");
    assert.equal(blank_role.messages()[0].content, "");
    assert.equal(blank_role.messages()[0].parts.length(), 1);
    assert.equal(blank_role.messages()[0].parts[0], "")
}

// ─── 2. role metadata preservation and isolation ──────────────────────────────

function apa_metadata_survives() -> json {
    own cached = ai.Role { name: "system", metadata: { "cache_control": { "type": "ephemeral" } } };
    own p = apa_prompt`${cached}Long shared preamble.${role("user")}Hi World!`;
    own out: json[] = [];
    for (borrow m in p.messages()) {
        out.push({ "role": m.role, "metadata": baml.json.from(m.metadata) });
    }
    out
}

test "message_metadata_survives_prompt_assembly" {
    own expected: json = [
        { "role": "system", "metadata": { "cache_control": { "type": "ephemeral" } } },
        { "role": "user", "metadata": {} },
    ];
    assert.equal(apa_metadata_survives(), expected)
}

function apa_each_role_metadata() -> json {
    own system = ai.Role { name: "system", metadata: { "cache_control": { "type": "ephemeral" } } };
    own user = ai.Role { name: "user", metadata: { "priority": 3 } };
    own p = apa_prompt`${system}Rules${user}Hello`;
    own out: json[] = [];
    for (borrow m in p.messages()) {
        out.push({ "role": m.role, "metadata": baml.json.from(m.metadata) });
    }
    out
}

test "each_role_keeps_its_metadata" {
    own expected: json = [
        { "role": "system", "metadata": { "cache_control": { "type": "ephemeral" } } },
        { "role": "user", "metadata": { "priority": 3 } },
    ];
    assert.equal(apa_each_role_metadata(), expected)
}

function apa_messages_are_isolated() -> string {
    own meta: map<string, json> = { "tag": "original" };
    own r = ai.Role { name: "system", metadata: meta.clone() };
    own p = apa_prompt`${r}Hello`;
    // Mutating caller metadata after assembly must not affect the assembled prompt.
    meta["tag"] = "mutated_caller";
    // Mutating returned messages/parts/metadata must not affect subsequent calls.
    own first = p.messages();
    own ai.PromptMessage { parts, metadata } = first.remove(0);
    parts.push("extra");
    metadata["tag"] = "mutated_returned";
    own second = p.messages();
    own tag = match (second[0].metadata.get("tag")) {
        borrow s: string => s,
        _ => "missing",
    };
    `${tag}|${second[0].parts.length()}`
}

test "prompt_messages_are_isolated_from_mutation" {
    assert.equal(apa_messages_are_isolated(), "original|1")
}

// ─── 3. assemble_llm_prompt synthetic system role ─────────────────────────────

function apa_llm_roleless() -> ai.Prompt {
    own parts: string[] = ["  Hello, ", "! Age ", ".  "];
    own values: unknown[] = ["Alice", 30];
    ai.internal.assemble_llm_prompt(parts, values)
}

test "assemble_llm_prompt_wraps_roleless_in_synthetic_system_without_trim" {
    own p = apa_llm_roleless();
    own msgs = p.messages();
    assert.equal(msgs.length(), 1);
    assert.equal(msgs[0].role, "system");
    assert.equal(msgs[0].content, "  Hello, Alice! Age 30.  ");
    assert.equal(baml.json.from(msgs[0].metadata), {});
    assert.equal(p.text(), "[system]\n  Hello, Alice! Age 30.  ")
}

function apa_llm_leading_prelude_before_role() -> ai.Prompt {
    own parts: string[] = ["  Leading prelude  ", "\n  User question  "];
    own values: unknown[] = [ai.internal.make_role("user")];
    ai.internal.assemble_llm_prompt(parts, values)
}

test "assemble_llm_prompt_trims_all_messages_when_any_authored_role_exists" {
    own p = apa_llm_leading_prelude_before_role();
    own msgs = p.messages();
    assert.equal(msgs.length(), 2);
    assert.equal(msgs[0].role, "system");
    assert.equal(msgs[0].content, "Leading prelude");
    assert.equal(baml.json.from(msgs[0].metadata), {});
    assert.equal(msgs[1].role, "user");
    assert.equal(msgs[1].content, "User question");
    assert.equal(p.text(), "[system]\nLeading prelude\n\n[user]\nUser question")
}

function apa_llm_leading_whitespace_before_explicit_role() -> ai.Prompt {
    own parts: string[] = ["   \n  ", "\n  Rules  \n", "\n  Hi  \n"];
    own values: unknown[] = [ai.internal.make_role("system"), ai.internal.make_role("user")];
    ai.internal.assemble_llm_prompt(parts, values)
}

test "assemble_llm_prompt_skips_synthetic_system_for_leading_whitespace_role" {
    own p = apa_llm_leading_whitespace_before_explicit_role();
    own msgs = p.messages();
    assert.equal(msgs.length(), 2);
    assert.equal(msgs[0].role, "system");
    assert.equal(msgs[0].content, "Rules");
    assert.equal(msgs[1].role, "user");
    assert.equal(msgs[1].content, "Hi")
}

// ─── 4. media parts & cache delimiters ────────────────────────────────────────

function apa_all_media_parts() -> string {
    own img = image.from_url("https://example.com/photo.png", "image/png");
    own sound = audio.from_url("https://example.com/sound.mp3", "audio/mpeg");
    own movie = video.from_url("https://example.com/movie.mp4", "video/mp4");
    own document = pdf.from_url("https://example.com/document.pdf", "application/pdf");
    own p = apa_prompt`before:${img}:${sound}:${movie}:${document}:after`;
    own kinds: string[] = [];
    for (borrow part in p.messages()[0].parts) {
        match (part) {
            borrow text: string => kinds.push(`text=${text}`),
            borrow i: baml.media.Image => kinds.push(`image=${i.url() ?? ""}`),
            borrow a: baml.media.Audio => kinds.push(`audio=${a.url() ?? ""}`),
            borrow v: baml.media.Video => kinds.push(`video=${v.url() ?? ""}`),
            borrow d: baml.media.Pdf => kinds.push(`pdf=${d.url() ?? ""}`),
            borrow delimiter: ai.CacheDelimiter => kinds.push(`cache=${baml.json.stringify(delimiter.args)}`),
        }
    }
    kinds.join("|")
}

test "message_parts_preserve_all_media_structurally" {
    assert.equal(
        apa_all_media_parts(),
        "text=before:|image=https://example.com/photo.png|text=:|audio=https://example.com/sound.mp3|text=:|video=https://example.com/movie.mp4|text=:|pdf=https://example.com/document.pdf|text=:after",
    )
}

function apa_media_base64_and_whitespace_drop() -> string {
    own short_img = image.from_base64("YWJj", "image/png");
    own long_img = image.from_base64("0123456789abcdef", "image/png");
    own p = apa_prompt`  ${short_img}   ${long_img}  `;
    own msgs = p.messages();
    `${msgs[0].parts.length()}|${msgs[0].content}`
}

test "media_base64_formatting_and_whitespace_between_media_dropped" {
    assert.equal(
        apa_media_base64_and_whitespace_drop(),
        "2|image::base64(YWJj, len=4)image::base64(01234...bcdef, len=16)",
    )
}

function apa_cache_delimiter_parts() -> json {
    own img = image.from_url("https://example.com/photo.png", "image/png");
    own p = apa_prompt`${role("system")}
        Be terse.
        ${role("user")}
        before ${img} after
        ${cache(args = { "type": "default", "ttl": "1h" })}
        question
    `;
    own out: json[] = [];
    for (borrow message in p.messages()) {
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
    assert.equal(apa_cache_delimiter_parts(), expected)
}

function apa_cache_delimiter_text() -> string {
    own marked = apa_prompt`${role("user")}stable ${cache(args = { "type": "default" })}variable ${cache(args = { "type": "default" })}`;
    own plain = apa_prompt`${role("user")}stable variable `;
    [
        marked.text(),
        (marked.text() == plain.text()).to_string(),
        marked.messages()[0].content,
        marked.messages()[0].parts.length().to_string(),
    ].join("|")
}

test "cache_delimiter_holds_no_text" {
    assert.equal(apa_cache_delimiter_text(), "[user]\nstable variable|true|stable variable|4")
}

// ─── 5. composites, ToString overrides, and nested media ──────────────────────

function apa_composites_and_enum() -> string {
    own pt = ApaPoint { x: 1, y: 2 };
    own xs = [10, 20, 30];
    own cat = ApaCategory.SPORTS;
    own from_prompt = apa_prompt`Point ${pt.clone()} list ${xs.clone()} cat ${cat}`.text();
    own from_string = `Point ${pt} list ${xs} cat ${cat}`;
    from_prompt + " <=> " + from_string
}

test "prompt_interpolates_class_array_and_enum_like_ordinary_string" {
    assert.equal(
        apa_composites_and_enum(),
        "Point ApaPoint { x: 1, y: 2 } list [10, 20, 30] cat SPORTS <=> Point ApaPoint { x: 1, y: 2 } list [10, 20, 30] cat SPORTS",
    )
}

function apa_tostring_override() -> string {
    own v = ApaLabeled { tag: "hi" };
    apa_prompt`${role("system")}head ${v.clone()}${role("user")}tail ${v}`.text()
}

test "prompt_interpolation_honors_to_string_override" {
    assert.equal(apa_tostring_override(), "[system]\nhead LBL<hi>\n\n[user]\ntail LBL<hi>")
}

function apa_nested_media() -> string {
    own bundle = ApaMediaBundle {
        picture: image.from_url("https://example.com/picture.png", "image/png"),
        sound: audio.from_url("https://example.com/sound.wav", "audio/wav"),
        clip: video.from_url("https://example.com/clip.mp4", "video/mp4"),
        document: pdf.from_url("https://example.com/document.pdf", "application/pdf"),
    };
    own envelope = ApaMediaEnvelope {
        primary: bundle.clone(),
        gallery: [bundle.clone()],
        lookup: { "copy": bundle },
    };
    apa_prompt`${role("user")}Inspect ${envelope}`.text()
}

test "prompt_preserves_media_nested_in_classes_arrays_and_maps" {
    own rendered = apa_nested_media();
    assert.contains(rendered, "[user]\nInspect ApaMediaEnvelope");
    assert.contains(rendered, "primary: ApaMediaBundle");
    assert.contains(rendered, "gallery: [ApaMediaBundle");
    assert.contains(rendered, "lookup: {\"copy\": ApaMediaBundle");
    assert.contains(rendered, "image::url(https://example.com/picture.png, loaded=false)");
    assert.contains(rendered, "audio::url(https://example.com/sound.wav, loaded=false)");
    assert.contains(rendered, "video::url(https://example.com/clip.mp4, loaded=false)");
    assert.contains(rendered, "pdf::url(https://example.com/document.pdf, loaded=false)");
    assert.is_true(!rendered.includes("rust_data"))
}

function apa_nested_media_in_tuple() -> string {
    own img = image.from_url("https://example.com/tuple.png", "image/png");
    own pair = ("label", img);
    own p = apa_prompt`${pair}`;
    `${p.messages()[0].parts.length()}|${p.text()}`
}

test "prompt_preserves_media_nested_in_tuple" {
    assert.equal(
        apa_nested_media_in_tuple(),
        "3|(\"label\",image::url(https://example.com/tuple.png, loaded=false))",
    )
}

function apa_nested_tostring_and_media() -> string {
    own value = ApaLabeledMedia {
        label: ApaLabeled { tag: "hi" },
        picture: image.from_url("https://example.com/picture.png", "image/png"),
    };
    apa_prompt`${value}`.text()
}

test "prompt_preserves_nested_tostring_overrides_beside_media" {
    assert.equal(
        apa_nested_tostring_and_media(),
        "ApaLabeledMedia { label: LBL<hi>, picture:image::url(https://example.com/picture.png, loaded=false)}",
    )
}

function apa_parent_tostring_owns_media() -> string {
    own value = ApaRedactedMedia {
        picture: image.from_url("https://example.com/secret.png", "image/png"),
    };
    own p = apa_prompt`${value}`;
    `${p.messages()[0].parts.length()}|${p.text()}`
}

test "prompt_parent_tostring_override_owns_media_subtree" {
    assert.equal(apa_parent_tostring_owns_media(), "1|REDACTED")
}

// ─── 6. dynamic control flow (${for}, ${if}) inside tagged prompt ─────────────

function apa_dynamic_template() -> string {
    own items = ["alpha", "beta"];
    own include_note = true;
    apa_prompt`${role("user")}Items:${for (borrow x in items)} [${x}]${endfor}${if (include_note)} (done)${endif}`.text()
}

test "prompt_supports_for_and_if_in_tagged_template" {
    assert.equal(apa_dynamic_template(), "[user]\nItems: [alpha] [beta] (done)")
}

// ─── 7. non-JSON metadata / cache args panic ──────────────────────────────────

function apa_non_finite_cache_panic() -> string {
    {
        own _ = apa_prompt`Hello.${cache(args = { "ttl": float.nan() })}`;
        "rendered"
    } catch_all_panics (e) {
        baml.panics.UserPanic => e.message,
        _ => "other",
    }
}

function apa_non_finite_role_panic() -> string {
    {
        own _ = apa_prompt`${role("user", metadata = { "weight": float.inf() })}Hello.`;
        "rendered"
    } catch_all_panics (e) {
        baml.panics.UserPanic => e.message,
        _ => "other",
    }
}

test "non_json_prompt_metadata_and_cache_args_panic" {
    own cache_msg = apa_non_finite_cache_panic();
    assert.contains(cache_msg, "the `args` of an `ai.CacheDelimiter`:");
    assert.contains(cache_msg, "NaN");

    own role_msg = apa_non_finite_role_panic();
    assert.contains(role_msg, "the `metadata` of role `user`:");
    assert.contains(role_msg, "inf")
}
