// `baml.url.Url` as a map key and sort element, JSON and LLM-output codecs,
// request construction, `ws.connect` and rendering of causes.

class Link {
    url: baml.url.Url,
}

function decode_via_llm_output<T extends sap.FromLlmOutput>(shape: T.Shape) -> T throws baml.json.DecodeError {
    T.from_llm_output(shape)
}

function link_url_a() -> baml.url.Url throws never {
    baml.url.parse("HTTPS://A.EXAMPLE.COM:443/") catch (_) { _ => baml.sys.panic("ua") }
}

function link_url_b() -> baml.url.Url throws never {
    baml.url.parse("https://b.example.com/") catch (_) { _ => baml.sys.panic("ub") }
}

// ─── collections ──────────────────────────────────────────────────────────────

test "urls_are_map_keys_by_normalized_form" {
    own m: map<baml.url.Url, string> = {};
    m[link_url_a()] = "alpha";
    m[link_url_b()] = "beta";
    own u_a2 = baml.url.parse("https://a.example.com/") catch (_) { _ => baml.sys.panic("ua2") };
    assert.equal(m.get(u_a2), "alpha");
    assert.equal(m.get(link_url_b()), "beta")
}

test "urls_sort" {
    own arr: baml.url.Url[] = [link_url_b(), link_url_a()];
    arr.sort();
    assert.is_true(arr[0] == link_url_a());
    assert.is_true(arr[1] == link_url_b())
}

// ─── JSON ─────────────────────────────────────────────────────────────────────

test "url_field_encodes_as_a_normalized_string_and_decodes_back" {
    own link = Link { url: link_url_a() };
    own encoded = baml.json.stringify(link) catch (_) { _ => baml.sys.panic("stringify") };
    own decoded = baml.json.decode<Link>(encoded) catch (_) { _ => baml.sys.panic("decode") };
    assert.equal(encoded, "{\"url\":\"https://a.example.com/\"}");
    assert.is_true(decoded.url == link_url_a())
}

test "decoding_a_non_url_string_is_a_decode_error" {
    own rejected = {
        own _ = baml.json.decode<baml.url.Url>("\"not a url\"");
        false
    } catch (_) {
        baml.json.DecodeError => true,
        _ => false,
    };
    assert.is_true(rejected)
}

// ─── FromLlmOutput ────────────────────────────────────────────────────────────

test "from_llm_output_parses_through_a_generic_bound" {
    own llm_url = decode_via_llm_output<baml.url.Url>("HTTPS://EXAMPLE.COM:443/path") catch (_) {
        _ => baml.sys.panic("from_llm_output url"),
    };
    assert.equal(llm_url.as_str(), "https://example.com/path")
}

test "from_llm_output_falls_back_when_the_text_is_not_a_url" {
    own llm_fallback: baml.url.Url | string = decode_via_llm_output<baml.url.Url>("not a valid url") catch (_) {
        baml.json.DecodeError => "not a valid url",
    };
    own fell_back = match (llm_fallback) {
        borrow s: string => s == "not a valid url",
        _ => false,
    };
    assert.is_true(fell_back)
}

// ─── http and ws ──────────────────────────────────────────────────────────────

test "request_from_url_keeps_the_normalized_string" {
    own req = baml.http.Request.from_url(link_url_a());
    assert.equal(req.url, "https://a.example.com/")
}

test "ws_connect_accepts_a_url_value" {
    own ws_url = baml.url.parse("ws://127.0.0.1:1/ws") catch (_) { _ => baml.sys.panic("ws_url") };
    own failed = {
        own _ = baml.ws.connect(ws_url, {}, timeout = baml.time.Duration.from_milliseconds(200));
        false
    } catch (_) {
        baml.errors.Io => true,
        baml.errors.Timeout => true,
    };
    assert.is_true(failed)
}

// ─── rendering ────────────────────────────────────────────────────────────────

test "render_cause_keeps_the_to_string_of_urls_origins_and_holders" {
    own u_a = link_url_a();
    borrow link = Link { url: u_a };
    assert.equal(reflect._render_cause(u_a), "https://a.example.com/");
    assert.equal(reflect._render_cause(u_a.origin()), "https://a.example.com");
    assert.is_true(reflect._render_cause(link).includes("https://a.example.com/"))
}
