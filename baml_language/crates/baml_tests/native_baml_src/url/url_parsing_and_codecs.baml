// `baml.url`: parsing, hosts, origins, paths, queries, percent and form codecs,
// setters and file paths.

function must_url(s: string) -> baml.url.Url throws never {
    baml.url.parse(s) catch (_) {
        baml.url.Error => baml.sys.panic(`parse failed: ${s}`),
    }
}

// ─── parsing and joining ──────────────────────────────────────────────────────

test "parse_normalizes_scheme_host_and_default_port" {
    own base = must_url("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html");
    assert.equal(base.to_string(), "https://example.com/docs/v1/guide.html")
}

test "join_resolves_dot_dot_and_appends_query_pairs" {
    own base = must_url("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html");
    own api = (base.join("../v2/items") catch (_) {
        baml.url.Error => baml.sys.panic("join failed"),
    })
        .append_query_pair("tag", "a&b")
        .append_query_pair("limit", "25");
    assert.equal(api.to_string(), "https://example.com/docs/v2/items?tag=a%26b&limit=25")
}

test "parse_with_base_resolves_a_relative_reference" {
    own base = must_url("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html");
    own rel = baml.url.parse("../other", base = base) catch (_) {
        baml.url.Error => baml.sys.panic("parse with base failed"),
    };
    assert.equal(rel.as_str(), "https://example.com/docs/other")
}

test "try_parse_and_is_valid" {
    own base = must_url("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html");
    assert.is_true(baml.url.try_parse("https://ok.test") != null);
    assert.is_true(baml.url.try_parse("not a url") == null);
    assert.equal(baml.url.try_parse("/x", base = base)?.as_str(), "https://example.com/x");
    assert.is_true(baml.url.is_valid("https://ok.test"));
    assert.is_true(!baml.url.is_valid("/rel"));
    assert.is_true(baml.url.is_valid("/rel", base = base))
}

test "parse_error_carries_kind_message_and_input" {
    own described = {
        own _ = baml.url.parse("/no-base");
        "none"
    } catch (e) {
        baml.url.Error => `${e.kind}|${e.to_string().length() > 0}|${e.input}`,
    };
    assert.equal(described, "RelativeWithoutBase|true|/no-base")
}

// ─── hosts ────────────────────────────────────────────────────────────────────

test "internationalized_domain_is_punycoded" {
    own idn = must_url("https://MÜNCHEN.de");
    assert.equal(idn.as_str(), "https://xn--mnchen-3ya.de/");
    own name = match (idn.host()) {
        borrow d: baml.url.Domain => d.name,
        _ => "bad",
    };
    assert.equal(name, "xn--mnchen-3ya.de")
}

test "short_ipv4_host_is_expanded" {
    own v4 = must_url("http://127.1:80/a");
    own text = match (v4.host()) {
        borrow ip: baml.url.Ipv4 => ip.to_string(),
        _ => "bad",
    };
    assert.equal(text, "127.0.0.1")
}

test "ipv6_hosts_are_compressed_and_bracketed" {
    own v6 = must_url("http://[2001:0db8:0000:0000::1]:8080/");
    own v6_lo = must_url("http://[::1]/");
    own long = match (v6.host()) {
        borrow ip: baml.url.Ipv6 => `${ip.address()}/${ip.to_string()}`,
        _ => "bad",
    };
    own lo = match (v6_lo.host()) {
        borrow ip: baml.url.Ipv6 => `${ip.address()}/${ip.to_string()}`,
        _ => "bad",
    };
    assert.equal(long, "2001:db8::1/[2001:db8::1]");
    assert.equal(lo, "::1/[::1]")
}

test "hosts_compare_and_equate" {
    own d1 = baml.url.Domain { name: "a.com" };
    own d2 = baml.url.Domain { name: "b.com" };
    own ip1 = baml.url.Ipv4 { octets: (10, 0, 0, 1) };
    own ip2 = baml.url.Ipv4 { octets: (127, 0, 0, 1) };
    assert.is_true(d1 < d2);
    assert.is_true(ip1 < ip2);
    assert.is_true(d1 == baml.url.Domain { name: "a.com" })
}

test "parse_host_reads_a_short_ipv4" {
    own host = baml.url.parse_host("127.1") catch (_) {
        baml.url.Error => baml.sys.panic("parse_host failed"),
    };
    own text = match (host) {
        borrow ip: baml.url.Ipv4 => ip.to_string(),
        _ => "bad",
    };
    assert.equal(text, "127.0.0.1")
}

// ─── origins ──────────────────────────────────────────────────────────────────

test "tuple_origins_ignore_path_query_and_default_port" {
    own a = must_url("HTTPS://EXAMPLE.COM:443/a");
    own b = must_url("https://example.com/b?x=1");
    own c = must_url("https://example.com:8443/b");
    own blob = must_url("blob:https://example.com/uuid-1");
    own oa = a.origin();
    own oc = c.origin();
    assert.is_true(oa.is_tuple());
    assert.is_true(!oa.is_opaque());
    assert.is_true(oa == b.origin());
    assert.is_true(oa == blob.origin());
    assert.is_true(oa != oc);
    assert.equal(oa.scheme(), "https");
    assert.equal(oa.host_str(), "example.com");
    assert.equal(oa.port(), 443);
    assert.equal(oa.to_string(), "https://example.com");
    assert.equal(oc.to_string(), "https://example.com:8443")
}

test "opaque_origins_are_only_equal_to_themselves" {
    own of1 = must_url("file:///tmp/a").origin();
    own of2 = must_url("file:///tmp/a").origin();
    own od = must_url("data:text/plain,hi").origin();
    own om = must_url("mailto:a@example.com").origin();
    assert.is_true(of1.is_opaque());
    assert.is_true(!of1.is_tuple());
    assert.equal(of1.scheme(), null);
    assert.equal(of1.host(), null);
    assert.equal(of1.host_str(), null);
    assert.equal(of1.port(), null);
    assert.equal(of1.to_string(), "null");
    assert.is_true(of1 == of1);
    assert.is_true(of1 != of2);
    assert.is_true(of1 != od);
    assert.is_true(od != om)
}

test "origins_as_map_keys" {
    own oa = must_url("HTTPS://EXAMPLE.COM:443/a").origin();
    own ob = must_url("https://example.com/b?x=1").origin();
    own of1 = must_url("file:///tmp/a").origin();
    own of2 = must_url("file:///tmp/a").origin();
    own omap: map<baml.url.Origin, string> = {};
    omap[oa] = "example";
    omap[of1] = "file1";
    own keys = omap.keys().collect();
    assert.equal(omap.get(ob), "example");
    assert.equal(omap.get(keys[1]), "file1");
    assert.equal(omap.get(of2), null)
}

// ─── paths, queries and codecs ────────────────────────────────────────────────

function url_with_parts() -> baml.url.Url {
    must_url("https://user:pass@example.com/a/b%2Fc/d?tag=x+y&tag=z&empty=#frag")
}

test "userinfo_fragment_and_path_segments" {
    own u = url_with_parts();
    own segs = u.path_segments() ?? [];
    assert.equal(u.username(), "user");
    assert.equal(u.password(), "pass");
    assert.equal(u.fragment(), "frag");
    assert.equal(segs.length(), 3);
    assert.equal(segs[1], "b%2Fc")
}

test "cannot_be_a_base_urls_have_no_path_segments" {
    own mailto = must_url("mailto:a@example.com");
    assert.is_true(mailto.cannot_be_a_base());
    assert.equal(mailto.path_segments(), null)
}

test "absent_and_empty_query_differ" {
    assert.equal(must_url("https://example.com/").query(), null);
    assert.equal(must_url("https://example.com/?").query(), "")
}

test "query_pairs_decode_plus_and_keep_order" {
    own u = url_with_parts();
    own pairs = u.query_pairs();
    assert.equal(pairs.length(), 3);
    assert.equal(pairs[0], ("tag", "x y"));
    assert.equal(pairs[1], ("tag", "z"));
    assert.equal(pairs[2], ("empty", ""));
    assert.equal(u.query_param("tag"), "x y");
    assert.equal(u.query_param("missing"), null)
}

test "percent_codecs" {
    assert.equal(baml.url.percent_encode("AZaz09-._~ /?&+#é"), "AZaz09-._~%20%2F%3F%26%2B%23%C3%A9");
    assert.equal(baml.url.percent_decode("b%2Fc%20%C3%A9"), "b/c é");
    own pb = baml.url.percent_decode_bytes("%FF%00a");
    assert.equal(pb.length(), 3);
    assert.equal(pb[0], 255);
    assert.equal(pb[1], 0);
    assert.equal(pb[2], 97)
}

test "form_urlencoding_round_trips_repeated_keys" {
    own fe = baml.url.form_urlencode([("a", "1 2"), ("tag", "a&b"), ("a", "3")]);
    assert.equal(fe, "a=1+2&tag=a%26b&a=3");
    own fd = baml.url.form_urldecode(fe);
    assert.equal(fd.length(), 3);
    assert.equal(fd[0], ("a", "1 2"));
    assert.equal(fd[1], ("tag", "a&b"));
    assert.equal(fd[2], ("a", "3"))
}

// ─── setters and file paths ───────────────────────────────────────────────────

function url_orig() -> baml.url.Url {
    must_url("https://example.com/old?a=1#oldf")
}

function url_rebuilt() -> baml.url.Url throws never {
    own u1 = (url_orig().with_scheme("http") catch (_) { _ => baml.sys.panic("ws") })
        .with_username("alice") catch (_) { _ => baml.sys.panic("wu") };
    own u2 = (u1.with_password("s3cr3t") catch (_) { _ => baml.sys.panic("wp") })
        .with_host("api.example.com") catch (_) { _ => baml.sys.panic("wh") };
    own u3 = (u2.with_port(8080) catch (_) { _ => baml.sys.panic("wport") })
        .with_path("/v2/users") catch (_) { _ => baml.sys.panic("wpath") };
    u3.with_query_pairs([("k", "v 1")]).with_fragment("top")
}

test "setters_rebuild_a_url" {
    assert.equal(url_orig().as_str(), "https://example.com/old?a=1#oldf");
    assert.equal(url_rebuilt().as_str(), "http://alice:s3cr3t@api.example.com:8080/v2/users?k=v+1#top")
}

test "clearing_query_and_fragment" {
    own cleared = url_rebuilt().with_query_pairs([]).with_fragment(null);
    assert.equal(cleared.query(), null);
    assert.equal(cleared.fragment(), null)
}

test "default_port_is_dropped" {
    own u = url_orig().with_port(443) catch (_) { _ => baml.sys.panic("defport") };
    assert.equal(u.port(), null)
}

test "setter_errors_report_their_kind" {
    own mailto = must_url("mailto:a@example.com");
    own orig = url_orig();
    own err_path = { own _ = mailto.with_path("/x"); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    own err_port_neg = { own _ = orig.with_port(-1); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    own err_port_hi = { own _ = orig.with_port(65536); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    own err_scheme = { own _ = orig.with_scheme("mailto"); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    assert.equal(err_path, "CannotBeABase");
    assert.equal(err_port_neg, "InvalidPort");
    assert.equal(err_port_hi, "InvalidPort");
    assert.equal(err_scheme, "InvalidScheme")
}

test "file_paths_round_trip" {
    own fp = baml.url.from_file_path("/tmp/hello world/test.txt") catch (_) { _ => baml.sys.panic("ffp") };
    own back = fp.to_file_path() catch (_) { _ => baml.sys.panic("tfp") };
    assert.equal(fp.as_str(), "file:///tmp/hello%20world/test.txt");
    assert.equal(back, "/tmp/hello world/test.txt")
}

test "file_path_errors_report_their_kind" {
    own err_rel_fp = { own _ = baml.url.from_file_path("relative/a.txt"); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    own err_http_fp = { own _ = url_orig().to_file_path(); "ok" } catch (e) { baml.url.Error => `${e.kind}` };
    assert.equal(err_rel_fp, "InvalidFilePath");
    assert.equal(err_http_fp, "InvalidFilePath")
}
