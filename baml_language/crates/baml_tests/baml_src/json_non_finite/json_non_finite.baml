// NaN and the infinities in `baml.json`: JSON text has none, so `stringify`
// refuses them, and text that would need one does not parse. A `json` value
// is in memory and holds them, so `from` keeps them and `to<float>` takes
// them. Also the `reason` tag of every value with no JSON form.

class NonFiniteHolder {
    n: float,
}

function stringify_reason(value: unknown) -> string {
    baml.json.stringify(value) catch (e) {
        baml.json.SerializationError => e.reason + " at '" + e.path + "': " + e.message,
    }
}

test "stringify refuses NaN and the infinities (B-1818)" {
    assert.equal(
        stringify_reason(NonFiniteHolder { n: float.nan() }),
        "non_finite at '.n': NaN has no JSON form: a JSON number is finite",
    );
    assert.equal(
        stringify_reason([1.5, float.inf()]),
        "non_finite at '[1]': inf has no JSON form: a JSON number is finite",
    );
    assert.equal(
        stringify_reason({ "low": -float.inf() }),
        "non_finite at '[\"low\"]': -inf has no JSON form: a JSON number is finite",
    );
    assert.equal(
        stringify_reason(NonFiniteHolder { n: float.nan() }),
        stringify_reason(NonFiniteHolder { n: float.nan() }),
    )
}

test "stringify refuses NaN inside a json value" {
    own doc: json = { "items": [1, float.nan()] };
    assert.equal(
        stringify_reason(doc),
        "non_finite at '[\"items\"][1]': NaN has no JSON form: a JSON number is finite",
    )
}

class NonFiniteOverride {
    label: string,
}

implement baml.ToJson for NonFiniteOverride {
    function to_json(self) -> json {
        { "label": self.label, "score": float.nan() }
    }
}

test "stringify refuses NaN an override returns" {
    assert.equal(
        stringify_reason([NonFiniteOverride { label: "a" }]),
        "non_finite at '[0][\"score\"]': NaN has no JSON form: a JSON number is finite",
    )
}

test "from keeps NaN in the json value" {
    own j = baml.json.from(NonFiniteHolder { n: float.nan() });
    own n = baml.json.path<float>(j, ".n");
    assert.is_true(n.is_nan());
    own inf = baml.json.path<float>(baml.json.from([float.inf()]), "[0]");
    assert.is_true(inf.is_infinite());
    own overridden = baml.json.from(NonFiniteOverride { label: "a" });
    assert.is_true(baml.json.path<float>(overridden, ".score").is_nan())
}

test "to takes NaN and the infinities for a float" {
    own holder = baml.json.to<NonFiniteHolder>({ "n": float.nan() });
    assert.is_true(holder.n.is_nan());
    assert.is_true(baml.json.to<float>(float.inf()).is_infinite());
    own either = baml.json.to<float | int>(float.nan());
    assert.is_true(either is float)
}

test "a json target keeps NaN" {
    own copied = baml.json.to<json>({ "n": float.nan() });
    assert.is_true(baml.json.path<float>(copied, ".n").is_nan())
}

function parse_message(text: string) -> string {
    {
        own _ = baml.json.parse(text);
        "parsed"
    } catch (e) {
        baml.json.ParseError => e.message,
    }
}

function decode_message<T>(text: string) -> string {
    {
        own _ = baml.json.decode<T>(text);
        "decoded"
    } catch (e) {
        baml.json.ParseError => "ParseError: " + e.message,
        baml.json.DecodeError => "DecodeError: " + e.message,
    }
}

test "a number past float does not parse (B-1818)" {
    assert.equal(
        parse_message("1e400"),
        "number out of range at line 1 column 5",
    );
    assert.equal(
        parse_message("[1, -2.5e999]"),
        "number out of range at line 1 column 12",
    );
    assert.equal(
        decode_message<float>("1e400"),
        "ParseError: number out of range at line 1 column 5",
    );
    assert.equal(
        decode_message<NonFiniteHolder>("{\"n\": 1e400}"),
        "ParseError: number out of range at line 1 column 11",
    );
    // A key `decode` skips is still checked.
    assert.equal(
        decode_message<NonFiniteHolder>("{\"n\": 1, \"x\": 1e400}"),
        "ParseError: number out of range at line 1 column 19",
    );
    assert.equal(
        decode_message<json>("1e400"),
        "ParseError: number out of range at line 1 column 5",
    )
}

test "a tiny number is zero and a huge integer is a bigint" {
    assert.equal(baml.json.decode<float>("1e-400"), 0.0);
    own big = baml.json.parse("1" + "0".repeat(400));
    assert.equal(big is bigint, true)
}

// ─── The reason tags ─────────────────────────────────────────────────────────

function from_reason(value: unknown) -> string {
    own j = baml.json.from(value) catch (e) {
        baml.json.SerializationError => {
            return e.reason;
        },
    };
    "ok"
}

function returns_one() -> int {
    1
}

test "each value with no JSON form names its reason" {
    own bytes = baml.Uint8Array.from_hex("00ff");
    assert.equal(from_reason(bytes), "uint8array");
    assert.equal(stringify_reason([bytes]).split(" ").at(0), "uint8array");
    assert.equal(from_reason(returns_one), "function");
    assert.equal(from_reason((x: int) -> int { x + 1 }), "function");
    assert.equal(from_reason({ "f": returns_one }), "function");
    scope {
        own task = spawn { 1 };
        assert.equal(from_reason(task), "future");
        own _ = await task;
    }
    own keyed: map<float, string> = {};
    keyed[1.5] = "one";
    assert.equal(from_reason(keyed), "map_key")
}

// A `json` value `sap.coerce` reads, or a prompt carries in a cache
// delimiter or a role's metadata, becomes JSON for the parser or the model,
// which has no NaN and no value that contains itself either. `coerce` raises
// its `ParseError`; a prompt panics, since its functions declare no error.

function coerce_message(value: json) -> string {
    {
        own _ = sap.coerce<float[]>(value);
        "coerced"
    } catch (e) {
        baml.errors.ParseError => e.message,
    }
}

function coerce_cyclic_rejected() -> void throws never {
    own _ = reflect.Package._compile(
        { "main.baml": `
            function bad() -> float[] throws baml.errors.ParseError {
                own doc: json[] = [1];
                doc.push(own doc);
                sap.coerce<float[]>(doc)
            }
        ` },
        {},
        {},
    ) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == "E0215") {
                    return;
                }
            }
            baml.sys.panic("expected E0215 for cyclic json array")
        },
    };
    baml.sys.panic("expected cyclic json array to fail compilation")
}

test "coerce refuses NaN in the json it reads" {
    assert.equal(
        coerce_message([1.5, float.nan()]),
        "schema-aligned parsing cannot read this value: NaN has no JSON form: a JSON number is finite, at `[1]`",
    );
    assert.equal(coerce_message([1.5, 2.5]), "coerced")
}

test "coerce refuses a json value that contains itself" {
    coerce_cyclic_rejected()
}

global NonFiniteClient = openai.GenericClient.new(
    model = "non-finite-test",
    base_url = "http://localhost:1234/v1",
);

function make_non_finite_client() -> ai.Client {
    openai.GenericClient.new(
        model = "non-finite-test",
        base_url = "http://localhost:1234/v1",
    )
}

function NonFiniteCache_spec(args: json) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "NonFiniteCache",
        target_function: NonFiniteCache,
        args: { "args": args.clone() },
        default_client: make_non_finite_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`Hello.${cache(args = args)}`,
    }
}

function NonFiniteCache(
    args: json,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    NonFiniteCache_spec(args = args).call(client = own client, on_event = own on_event)
}

function NonFiniteCache_render_prompt(args: json) -> ai.Prompt {
    NonFiniteCache_spec(args = args).prompt()
}

function NonFiniteRole_spec(metadata: map<string, json>) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "NonFiniteRole",
        target_function: NonFiniteRole,
        args: { "metadata": metadata.clone() },
        default_client: make_non_finite_client(),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`${role("user", metadata = metadata)}Hello.`,
    }
}

function NonFiniteRole(
    metadata: map<string, json>,
    own client: ai.Client? = null,
    own on_event: ((ai.events.Event) -> void)? = null,
) -> string {
    NonFiniteRole_spec(metadata = metadata).call(client = own client, on_event = own on_event)
}

function NonFiniteRole_render_prompt(metadata: map<string, json>) -> ai.Prompt {
    NonFiniteRole_spec(metadata = metadata).prompt()
}

function cache_render_message(args: json) -> string {
    {
        own _ = NonFiniteCache_render_prompt(args);
        "rendered"
    } catch_all_panics (e) {
        baml.panics.UserPanic => e.message,
        _ => "another error",
    }
}

function role_render_message(metadata: map<string, json>) -> string {
    {
        own _ = NonFiniteRole_render_prompt(metadata);
        "rendered"
    } catch_all_panics (e) {
        baml.panics.UserPanic => e.message,
        _ => "another error",
    }
}

test "a prompt part JSON cannot hold panics the prompt" {
    assert.equal(
        cache_render_message({ "ttl": float.nan() }),
        "the `args` of an `ai.CacheDelimiter`: NaN has no JSON form: a JSON number is finite, at `[\"ttl\"]`",
    );
    assert.equal(
        role_render_message({ "weight": float.inf() }),
        "the `metadata` of role `user`: inf has no JSON form: a JSON number is finite, at `[\"weight\"]`",
    );
    assert.equal(cache_render_message({ "ttl": "1h" }), "rendered");
    assert.equal(role_render_message({ "weight": 1.5 }), "rendered")
}
