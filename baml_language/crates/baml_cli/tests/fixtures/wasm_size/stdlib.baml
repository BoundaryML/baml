// The program of `e2e_stdlib_string_math_path_time_regex_crypto_random_sap` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
function test_string() -> string throws never {
    let s = "  Héllo, 🌍!  ";
    let t = s.trim();
    let lower = "ABCß".to_lower_case();
    let upper = "abc".to_upper_case();
    let inc = t.includes("🌍");
    let sw = t.starts_with("Hé");
    let ew = t.ends_with("!");
    let parts = "a,b,c".split(",");
    let chars = "hi🌍".split("");
    let lns = "one\r\ntwo\nthree\n".lines();
    let idx = "αβγβ".index_of("β") ?? -1;
    let lidx = "αβγβ".last_index_of("β") ?? -1;
    let neg_at = "αβ🌍".at(-1) ?? "?";
    let cp = "α🌍".code_point_at(1) ?? -1;
    let rep = "ha".repeat(3);
    let r1 = "foo bar foo".replace("foo", "baz");
    let r2 = "foo bar foo".replace_all("foo", "baz");
    let preds = `${"123".is_numeric()},${"abc".is_alphabetic()},${"a1".is_alphanumeric()},${"ABC".is_uppercase()},${"abc".is_lowercase()},${" \t".is_whitespace()},${"deadBEEF".is_ascii_hex()}`;
    let cps = "A🌍".to_code_points();
    let rt = string.from_code_points(cps) catch (_) {
        baml.errors.InvalidArgument => "bad",
    };
    let bad_cp = {
        let _ = string.from_code_points([0xD800]);
        "missed"
    } catch (_) {
        baml.errors.InvalidArgument => "invalid_cp",
    };
    `${t}|${lower}|${upper}|${inc},${sw},${ew}|${parts.length()},${chars.length()},${lns.length()}|${idx},${lidx},${neg_at},${cp}|${rep}|${r1}|${r2}|${preds}|${rt}|${bad_cp}`
}

function test_math() -> string throws never {
    let a = (-3.5).abs();
    let sg_nan = float.nan().signum() == 1.0 && float.nan().is_nan();
    let fl = (2.7).floor();
    let ce = (2.1).ceil();
    let ro = (2.5).round();
    let tr = (-2.9).trunc();
    let sq = (9.0).sqrt();
    let pw = (2.0).pow(3.0);
    let lg = (8.0).log(2.0);
    let l10 = (1000.0).log10();
    let cb = (27.0).cbrt();
    let hy = (3.0).hypot(4.0);
    let trig = (0.0).sin() == 0.0 && (0.0).cos() == 1.0 && (0.0).tan() == 0.0;
    let at2 = (0.0).atan2(1.0) == 0.0;
    let fp = float.parse("3.25") catch (_) {
        baml.errors.ParseError => -1.0,
    };
    let fp_bad = {
        let _ = float.parse("nope");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_f",
    };
    let itr = (-9.9).itrunc() catch (_) {
        baml.errors.InvalidArgument => 0,
    };
    let lz = (1).leading_zeros();
    let tz = (8).trailing_zeros();
    let co = (0b101101).count_ones();
    let ip = int.parse("-42") catch (_) {
        baml.errors.ParseError => 0,
    };
    let ip_bad = {
        let _ = int.parse("12x");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_i",
    };
    let cmp_ok = (1.5) < (2.5) && (1.5) < float.nan();
    `${a},${sg_nan},${fl},${ce},${ro},${tr},${sq},${pw},${lg},${l10},${cb},${hy},${trig},${at2}|${fp},${fp_bad},${itr}|${lz},${tz},${co},${ip},${ip_bad},${cmp_ok}`
}

function test_path_and_time() -> string throws never {
    let joined = baml.path.join(["/tmp", "sub", "file.txt"]);
    let par = baml.path.parent("/tmp/sub/file.txt") ?? "none";
    let is_abs = baml.path.is_absolute("/tmp/a");
    let is_rel = baml.path.is_absolute("rel/a");
    let abs_p = baml.path.absolute("child.txt", base = "/tmp/base") catch (_) {
        baml.errors.Io => "io_err",
    };

    let now_ok = baml.time.Instant.now().to_timestamp_seconds() > 1700000000n;
    let inst = baml.time.Instant.parse("2026-05-27T12:00:00Z") catch (_) {
        baml.errors.ParseError => baml.time.Instant.epoch(),
    };
    let bad_inst = {
        let _ = baml.time.Instant.parse("not-a-date");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "bad_inst",
    };
    let zdt = baml.time.ZonedDateTime.parse("2026-05-27T08:00:00-04:00[America/New_York]") catch (_) {
        baml.errors.ParseError => baml.time.ZonedDateTime.from_instant(baml.time.Instant.epoch(), "UTC"),
    };
    let sys_tz_ok = (baml.time.system_timezone() catch (_) {
        baml.errors.Io => "",
    }).length() > 0;
    let ny_off = baml.time.TimeZoneOffset.from_timezone("America/New_York", inst) catch (_) {
        baml.time.UnknownTimezoneError => baml.time.TimeZoneOffset.utc(),
    };
    let ny_hrs = ny_off.hours();
    `${joined}|${par}|${is_abs},${is_rel}|${abs_p}|${now_ok}|${inst.to_string()}|${bad_inst}|${zdt.to_instant().to_string()}|${sys_tz_ok}|${ny_hrs}`
}

function test_regex() -> string throws never {
    let re = baml.regex.new("(?P<word>\\w+)-(\\d+)") catch (_) {
        baml.regex.Error => baml.sys.panic("regex compile failed"),
    };
    let hm = re.has_match("🌍 foo-42 bar-99");
    let m1 = re.match_once("🌍 foo-42 bar-99");
    let m1_info = match (m1) {
        null => "none",
        let m: baml.regex.Match => {
            let w = match (m.named.get("word")) {
                let g: baml.regex.Group => `${g.text}@${g.start}..${g.end}`,
                _ => "?",
            };
            `${m.text}@${m.start}..${m.end}:${w}`
        },
    };
    let all_cnt = re.match_all("🌍 foo-42 bar-99").length();
    let full_ok = re.match_full("foo-42") != null && re.match_full("foo-42!") == null;
    let sp = (baml.regex.new("(,)") catch (_) {
        baml.regex.Error => baml.sys.panic("split regex"),
    }).split("a,b");
    let rep1 = "foo-42 bar-99".replace(re, "$word=$2");
    let rep_all = "foo-42 bar-99".replace_all(re, "$word=$2");
    let bt = baml.regex.new("(\\w+)=\\1", backtracking = true) catch (_) {
        baml.regex.Error => baml.sys.panic("bt regex"),
    };
    let bt_ok = bt.has_match("ab=ab") && !bt.has_match("ab=cd");
    let bad_pat = "(" + "unclosed";
    let bad_re = {
        let _ = baml.regex.new(bad_pat);
        "missed"
    } catch (e) {
        baml.regex.Error => `${e.kind}`,
    };
    let esc = baml.regex.escape("a+b?");
    `${hm}|${m1_info}|${all_cnt}|${full_ok}|${sp.join("/")}|${rep1}|${rep_all}|${bt_ok}|${bad_re}|${esc}`
}

function test_crypto_random_sap() -> string throws never {
    let h = baml.crypto.Sha256.new();
    h.update("hel".to_utf8());
    h.update("lo".to_utf8());
    let digest = h.finish().to_hex();

    let seed = "0123456789abcdef0123456789abcdef".to_utf8();
    let x1 = baml.random.Xoshiro256PlusPlus.new(seed = seed);
    let x2 = baml.random.Xoshiro256PlusPlus.new(seed = seed);
    let x_det = x1.random_int() == x2.random_int() && x1.random(8).to_hex() == x2.random(8).to_hex();

    let c1 = baml.random.ChaCha20.new(seed = seed);
    let c2 = baml.random.ChaCha20.new(seed = seed);
    let c_det = c1.random_int() == c2.random_int();

    let sys_len = baml.random.SystemRandom.get().random(16).length();

    let key32 = seed;
    let key16 = "0123456789abcdef".to_utf8();
    let nonce12 = "123456789012".to_utf8();
    let nonce24 = "123456789012123456789012".to_utf8();
    let pt = "secret payload".to_utf8();
    let aad = "header".to_utf8();

    let a256_ok = {
        let c = baml.crypto.Aes256GcmSiv.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let a128_ok = {
        let c = baml.crypto.Aes128GcmSiv.new(key16);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let cc_ok = {
        let c = baml.crypto.ChaCha20Poly1305.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        string.from_utf8(c.decrypt(nonce12, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let xcc_ok = {
        let c = baml.crypto.XChaCha20Poly1305.new(key32);
        let ct = c.encrypt(nonce24, pt, aad);
        string.from_utf8(c.decrypt(nonce24, ct, aad)) == "secret payload"
    } catch (_) {
        _ => false,
    };
    let tamper = {
        let c = baml.crypto.Aes256GcmSiv.new(key32);
        let ct = c.encrypt(nonce12, pt, aad);
        let _ = c.decrypt(nonce12, ct, "wrong-aad".to_utf8());
        "missed"
    } catch (_) {
        baml.crypto.DecryptionFailure => "dec_fail",
        _ => "other",
    };

    let sap_parse = {
        let _ = baml.sap.parse<int>("42");
        "missed"
    } catch (_) {
        baml.errors.ParseError => "sap_parse_err",
    };
    let sap_coerce = {
        let _ = baml.sap.coerce<int>(42);
        "missed"
    } catch (_) {
        baml.errors.ParseError => "sap_coerce_err",
    };

    `${digest}|${x_det},${c_det},${sys_len}|${a256_ok},${a128_ok},${cc_ok},${xcc_ok},${tamper}|${sap_parse},${sap_coerce}`
}

function main_test() -> string throws never {
    `${test_string()}\n${test_math()}\n${test_path_and_time()}\n${test_regex()}\n${test_crypto_random_sap()}`
}
