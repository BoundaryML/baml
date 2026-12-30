//! The codec end to end. Packs `tests/fixtures/codec.baml` with
//! `baml pack --native --shared` and drives it through the C functions:
//! round trips of every value kind in both forms, the union rules,
//! refusals, depth, bigints, enums, tuples, maps, thrown values and panics,
//! handles and host values, through `tests/common` and its generic
//! host-side decoder.
//!
//! Every call that the library accepts also runs the debug-build cross check
//! in `decode.rs`: the scanner walks the same bytes and must find exactly
//! the host value tokens, host function ids and handles the decoder read.
//!
//! Needs, built beforehand (see `tests/run-skeleton.sh`): `baml-cli`,
//! `libbex2_boundary.a` (`--features library`) and the `libstd_*.a`
//! archives.
#![cfg(all(unix, not(target_env = "musl")))]
#![cfg_attr(
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))),
    allow(dead_code)
)]
#![allow(
    clippy::wildcard_imports,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::undocumented_unsafe_blocks,
    clippy::too_many_lines,
    clippy::unused_self,
    unsafe_code
)]

mod common;
mod tmpdirs;

use common::*;
use serde_json::{Value as Json, json};

const EXITED: u32 = 3;
const REFUSED: u32 = 6;
const UNKNOWN_HANDLE: i32 = 5;

fn session() -> (std::sync::MutexGuard<'static, ()>, Session) {
    use_fixture("codec.baml");
    let g = serial();
    (g, Session::start())
}

/// Byte writer (host → library).
#[derive(Default, Clone)]
struct W(Vec<u8>);

impl W {
    fn new() -> Self {
        Self::default()
    }
    /// Presence byte before a top-level argument.
    fn arg(mut self) -> Self {
        self.0.push(1);
        self
    }
    fn omit(mut self) -> Self {
        self.0.push(0);
        self
    }
    fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i64(mut self, v: i64) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f64(mut self, v: f64) -> Self {
        self.0.extend_from_slice(&v.to_bits().to_le_bytes());
        self
    }
    fn blob(self, b: &[u8]) -> Self {
        let mut s = self.u32(b.len() as u32);
        s.0.extend_from_slice(b);
        s
    }
    fn str(self, s: &str) -> Self {
        self.blob(s.as_bytes())
    }
    /// Bytes as they are (an encoded value).
    fn raw(mut self, b: &[u8]) -> Self {
        self.0.extend_from_slice(b);
        self
    }
    fn bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Byte reader (library → host). Panics on short input: the library is trusted here.
struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn f64(&mut self) -> f64 {
        f64::from_bits(u64::from_le_bytes(self.take(8).try_into().unwrap()))
    }
    fn blob(&mut self) -> Vec<u8> {
        let n = self.u32() as usize;
        self.take(n).to_vec()
    }
    fn str(&mut self) -> String {
        String::from_utf8(self.blob()).unwrap()
    }
    fn done(&self) -> bool {
        self.p == self.b.len()
    }
}

fn text(r: &(u32, Vec<u8>)) -> String {
    String::from_utf8_lossy(&r.1).into_owned()
}

/// The host side of the tests: calls by name, decodes results with the
/// generic decoder driven by `describe`.
struct H {
    s: Session,
}

impl H {
    /// The next event that is not a drop notice (kinds 3 and 5).
    fn next_event(&self) -> (LibEvent, Vec<u8>) {
        loop {
            let (ev, bytes) = self
                .s
                .next_event(std::time::Duration::from_secs(10))
                .expect("an event");
            if ev.kind != 3 && ev.kind != 5 {
                return (ev, bytes);
            }
        }
    }

    fn sync(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        let (rc, r, b) = self.s.sync(name, args);
        assert_eq!(rc, OK, "{name}: call_sync returned {rc}");
        (r.status, b)
    }

    fn run(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        self.s.call_async(name, args)
    }

    fn func(&self, name: &str) -> &Json {
        &self.s.describe["functions"][self.s.id(name) as usize]
    }

    fn type_def(&self, id: u64) -> &Json {
        &self.s.describe["types"][id as usize]
    }

    fn type_id(&self, name: &str) -> u32 {
        self.s.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name || t["qualified_name"] == name)
            .unwrap_or_else(|| panic!("no type `{name}`"))["id"]
            .as_u64()
            .unwrap() as u32
    }

    fn release(&self, handle: u64) -> i32 {
        unsafe {
            let f: libloading::Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
                lib().get(b"baml_lib_release").unwrap();
            f(handle)
        }
    }

    fn stats(&self) -> Json {
        unsafe {
            let f: libloading::Symbol<'_, unsafe extern "C" fn(*mut u8, usize) -> usize> =
                lib().get(b"baml_lib_stats").unwrap();
            let n = f(std::ptr::null_mut(), 0);
            let mut buf = vec![0u8; n + 256];
            let n = f(buf.as_mut_ptr(), buf.len());
            buf.truncate(n);
            serde_json::from_slice(&buf).unwrap()
        }
    }

    /// Decodes a `Returned` result of `name` with the generic decoder.
    fn returned(&self, name: &str, (status, bytes): (u32, Vec<u8>)) -> Json {
        assert_eq!(
            status,
            RETURNED,
            "{name}: status {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let ret = self.func(name)["returns"].clone();
        let mut r = Rd::new(&bytes);
        let v = self.dec(&mut r, &ret);
        assert!(r.done(), "{name}: trailing result bytes");
        v
    }

    /// Generic typed decoder (library → host), driven by `describe`.
    fn dec(&self, r: &mut Rd<'_>, ty: &Json) -> Json {
        match ty["kind"].as_str().unwrap() {
            "int" => json!(r.i64()),
            "float" => json!(r.f64()),
            "bool" => json!(r.u8() != 0),
            "null" => Json::Null,
            "literal" if ty["bigint"] == true => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            "literal" => ty["value"].clone(),
            "string" => json!(r.str()),
            "uint8array" | "bytes" => json!(r.blob()),
            "bigint" => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            "class" => {
                let def = self.type_def(ty["id"].as_u64().unwrap()).clone();
                if def["kind"] == "opaque" {
                    json!({ "handle": r.u64() })
                } else {
                    self.dec_fields(r, &def)
                }
            }
            "opaque" | "function" | "future" => json!({ "handle": r.u64() }),
            "host_value" => {
                assert_eq!(r.u8(), 17, "a host value starts with tag 17");
                json!({ "host_value": r.u64() })
            }
            "enum" => {
                let def = self.type_def(ty["id"].as_u64().unwrap());
                def["variants"][r.u32() as usize].clone()
            }
            "optional" => {
                if r.u8() == 0 {
                    Json::Null
                } else {
                    self.dec(r, &ty["of"])
                }
            }
            "list" => {
                let n = r.u32();
                Json::Array((0..n).map(|_| self.dec(r, &ty["of"])).collect())
            }
            "map" => {
                let n = r.u32();
                Json::Array(
                    (0..n)
                        .map(|_| json!([self.dec(r, &ty["key"]), self.dec(r, &ty["value"])]))
                        .collect(),
                )
            }
            "tuple" => Json::Array(
                ty["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| self.dec(r, t))
                    .collect(),
            ),
            "union" => {
                let i = r.u32() as usize;
                json!({ "member": i, "value": self.dec(r, &ty["members"][i]) })
            }
            "unknown" | "interface" | "erased" => self.dyn_dec(r),
            other => panic!("cannot decode kind {other}"),
        }
    }

    fn dec_fields(&self, r: &mut Rd<'_>, def: &Json) -> Json {
        let mut obj = serde_json::Map::new();
        for f in def["fields"].as_array().unwrap() {
            obj.insert(
                f["name"].as_str().unwrap().to_string(),
                self.dec(r, &f["type"]),
            );
        }
        Json::Object(obj)
    }

    /// Generic self-describing decoder.
    fn dyn_dec(&self, r: &mut Rd<'_>) -> Json {
        match r.u8() {
            0 => Json::Null,
            1 => json!(r.u8() != 0),
            2 => json!(r.i64()),
            3 => json!(r.f64()),
            4 => json!(r.str()),
            5 => json!({ "bytes": r.blob() }),
            6 => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            7 => {
                let n = r.u32();
                Json::Array((0..n).map(|_| self.dyn_dec(r)).collect())
            }
            8 => {
                let n = r.u32();
                json!({ "map": (0..n).map(|_| json!([self.dyn_dec(r), self.dyn_dec(r)])).collect::<Vec<_>>() })
            }
            9 => {
                let n = r.u32();
                json!({ "tuple": (0..n).map(|_| self.dyn_dec(r)).collect::<Vec<_>>() })
            }
            10 => {
                let def = self.type_def(u64::from(r.u32())).clone();
                if def["kind"] == "opaque" {
                    json!({ "class": def["qualified_name"], "handle": r.u64() })
                } else {
                    json!({ "class": def["qualified_name"], "fields": self.dec_fields(r, &def) })
                }
            }
            11 => {
                let def = self.type_def(u64::from(r.u32())).clone();
                json!({ "enum": def["qualified_name"], "variant": def["variants"][r.u32() as usize] })
            }
            12 => {
                let h = r.u64();
                json!({ "handle": h, "kind": r.u8() })
            }
            13 => {
                let name = r.str();
                let n = r.u32();
                let mut fields = serde_json::Map::new();
                for _ in 0..n {
                    let k = r.str();
                    fields.insert(k, self.dyn_dec(r));
                }
                json!({ "class": name, "fields": fields })
            }
            14 => json!({ "enum": r.str(), "variant": r.str() }),
            16 => {
                let m = r.u32();
                json!({ "member_index": m })
            }
            17 => json!({ "host_value": r.u64() }),
            t => panic!("unknown dynamic tag {t}"),
        }
    }
}

fn host() -> (std::sync::MutexGuard<'static, ()>, H) {
    let (g, s) = session();
    (g, H { s })
}

/// Encodes `Person { name, age, tags, address { street, zip }, nick }`.
fn person(
    w: W,
    name: &str,
    age: i64,
    tags: &[&str],
    street: &str,
    zip: i64,
    nick: Option<&str>,
) -> W {
    let mut w = w.str(name).i64(age).u32(tags.len() as u32);
    for t in tags {
        w = w.str(t);
    }
    w = w.str(street).i64(zip);
    match nick {
        Some(n) => w.u8(1).str(n),
        None => w.u8(0),
    }
}

fn person_json(
    name: &str,
    age: i64,
    tags: &[&str],
    street: &str,
    zip: i64,
    nick: Option<&str>,
) -> Json {
    json!({
        "name": name, "age": age, "tags": tags,
        "address": { "street": street, "zip": zip },
        "nick": nick,
    })
}

/// Tag 16, a member index, then the member's typed form.
fn member(m: u32, typed: W) -> Vec<u8> {
    let mut v = vec![16];
    v.extend(m.to_le_bytes());
    v.extend(typed.bytes());
    v
}

/// A whole argument in the member form.
fn member_arg(m: u32, typed: W) -> Vec<u8> {
    let mut w = W::new().arg();
    w.0.extend(member(m, typed));
    w.bytes()
}

fn dyn_map(w: W, entries: &[(&str, &str)]) -> W {
    let mut w = w.u8(8).u32(entries.len() as u32);
    for (k, v) in entries {
        w = w.u8(4).str(k).u8(4).str(v);
    }
    w
}

// ============================================================================
// Values
// ============================================================================

#[test]
fn describe_lists_functions_and_types() {
    let (_g, h) = host();
    assert_eq!(h.s.describe["format"], 5);
    let f = h.func("with_default");
    assert_eq!(f["params"][0]["name"], "a");
    assert_eq!(f["params"][1]["has_default"], true);
    let person = h.type_def(u64::from(h.type_id("Person")));
    assert_eq!(person["kind"], "class");
    let color = h.type_def(u64::from(h.type_id("Color")));
    assert_eq!(color["variants"], json!(["Red", "Green", "Blue"]));
}

#[test]
fn scalars_round_trip() {
    let (_g, h) = host();
    for x in [0, 1, -1, i64::MIN, i64::MAX, 42] {
        let v = h.returned(
            "echo_int",
            h.sync("echo_int", &W::new().arg().i64(x).bytes()),
        );
        assert_eq!(v, json!(x));
    }
    for x in [0.0, -0.0, 1.5, f64::INFINITY, f64::MIN_POSITIVE, -1e300] {
        let (st, bytes) = h.sync("echo_float", &W::new().arg().f64(x).bytes());
        assert_eq!(st, RETURNED);
        assert_eq!(bytes, x.to_bits().to_le_bytes(), "float {x}");
    }
    let nan = f64::from_bits(0x7ff8_0000_0000_1234);
    let (_, bytes) = h.sync("echo_float", &W::new().arg().f64(nan).bytes());
    assert!(f64::from_bits(u64::from_le_bytes(bytes.try_into().unwrap())).is_nan());
    for b in [true, false] {
        let v = h.returned(
            "echo_bool",
            h.sync("echo_bool", &W::new().arg().u8(u8::from(b)).bytes()),
        );
        assert_eq!(v, json!(b));
    }
    let long = "λx.".repeat(3000);
    for s in ["", "Ada", "héllo wörld 🚀", long.as_str()] {
        let v = h.returned(
            "echo_string",
            h.sync("echo_string", &W::new().arg().str(s).bytes()),
        );
        assert_eq!(v, json!(s));
    }
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    for b in [&[][..], &[0, 1, 255][..], &big[..]] {
        let v = h.returned(
            "echo_bytes",
            h.sync("echo_bytes", &W::new().arg().blob(b).bytes()),
        );
        assert_eq!(v, json!(b));
    }
    let null = h.returned("echo_null", h.sync("echo_null", &W::new().arg().bytes()));
    assert_eq!(null, Json::Null);
    // The same through the async path.
    let v = h.returned(
        "echo_string",
        h.run("echo_string", &W::new().arg().str("as").bytes()),
    );
    assert_eq!(v, json!("as"));
}

#[test]
fn bigint_round_trip() {
    let (_g, h) = host();
    let mag30: Vec<u8> = (1..=30).collect();
    for (neg, mag) in [
        (false, vec![]),
        (false, vec![5]),
        (true, vec![1, 2, 3]),
        (false, mag30.clone()),
        (true, mag30),
        (false, vec![0, 0, 0, 0, 0, 0, 0, 0x80]),
        (true, vec![0, 0, 0, 0, 0, 0, 0, 0x80]),
    ] {
        let v = h.returned(
            "echo_bigint",
            h.sync(
                "echo_bigint",
                &W::new().arg().u8(u8::from(neg)).blob(&mag).bytes(),
            ),
        );
        assert_eq!(v, json!({ "neg": neg, "mag": mag }));
    }
    // Non-canonical input (trailing zero bytes, negative zero) comes back canonical.
    let v = h.returned(
        "echo_bigint",
        h.sync(
            "echo_bigint",
            &W::new().arg().u8(1).blob(&[0, 0, 0]).bytes(),
        ),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [] }));
    let v = h.returned(
        "echo_bigint",
        h.sync(
            "echo_bigint",
            &W::new()
                .arg()
                .u8(0)
                .blob(&[7, 0, 0, 0, 0, 0, 0, 0, 0, 0])
                .bytes(),
        ),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [7] }));
    // Arithmetic on the BAML side: 2^64 * 2 = 2^65.
    let v = h.returned(
        "bigint_double",
        h.sync(
            "bigint_double",
            &W::new()
                .arg()
                .u8(0)
                .blob(&[0, 0, 0, 0, 0, 0, 0, 0, 1])
                .bytes(),
        ),
    );
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 0, 2] })
    );
    let v = h.returned(
        "bigint_double",
        h.sync("bigint_double", &W::new().arg().u8(1).blob(&[3]).bytes()),
    );
    assert_eq!(v, json!({ "neg": true, "mag": [6] }));
}

#[test]
fn classes_enums_and_containers() {
    let (_g, h) = host();
    let args = person(
        W::new().arg(),
        "Ada",
        36,
        &["math", "engines"],
        "Main St",
        12345,
        Some("Countess"),
    );
    let v = h.returned("echo_person", h.sync("echo_person", &args.bytes()));
    assert_eq!(
        v,
        person_json(
            "Ada",
            36,
            &["math", "engines"],
            "Main St",
            12345,
            Some("Countess")
        )
    );
    let args = person(W::new().arg(), "Lin", 7, &[], "", 0, None);
    let v = h.returned("birthday", h.sync("birthday", &args.bytes()));
    assert_eq!(v, person_json("Lin", 8, &[], "", 0, None));

    let mut w = W::new().arg().u32(3);
    for i in 0..3 {
        w = person(w, &format!("p{i}"), i, &["t"], "s", i, None);
    }
    let v = h.returned("echo_people", h.sync("echo_people", &w.bytes()));
    assert_eq!(v.as_array().unwrap().len(), 3);
    assert_eq!(v[2]["name"], "p2");

    let v = h.returned(
        "echo_color",
        h.sync("echo_color", &W::new().arg().u32(1).bytes()),
    );
    assert_eq!(v, "Green");
    let v = h.returned(
        "next_color",
        h.sync("next_color", &W::new().arg().u32(2).bytes()),
    );
    assert_eq!(v, "Red");

    let v = h.returned(
        "echo_opt",
        h.sync("echo_opt", &W::new().arg().u8(1).i64(9).bytes()),
    );
    assert_eq!(v, json!(9));
    let v = h.returned(
        "echo_opt",
        h.sync("echo_opt", &W::new().arg().u8(0).bytes()),
    );
    assert_eq!(v, Json::Null);

    let v = h.returned(
        "echo_list",
        h.sync(
            "echo_list",
            &W::new().arg().u32(4).i64(1).i64(2).i64(3).i64(-4).bytes(),
        ),
    );
    assert_eq!(v, json!([1, 2, 3, -4]));
    let v = h.returned(
        "echo_list",
        h.sync("echo_list", &W::new().arg().u32(0).bytes()),
    );
    assert_eq!(v, json!([]));

    // Maps keep insertion order; a repeated key keeps its first position and the last value.
    let w = W::new()
        .arg()
        .u32(3)
        .str("z")
        .i64(1)
        .str("a")
        .i64(2)
        .str("z")
        .i64(3);
    let v = h.returned("echo_map", h.sync("echo_map", &w.bytes()));
    assert_eq!(v, json!([["z", 3], ["a", 2]]));
    // Enum keys.
    let w = W::new().arg().u32(2).u32(2).i64(20).u32(0).i64(1);
    let v = h.returned("echo_color_map", h.sync("echo_color_map", &w.bytes()));
    assert_eq!(v, json!([["Blue", 20], ["Red", 1]]));

    let v = h.returned(
        "echo_tuple",
        h.sync("echo_tuple", &W::new().arg().i64(5).str("five").bytes()),
    );
    assert_eq!(v, json!([5, "five"]));
    // Async.
    let v = h.returned(
        "echo_tuple",
        h.run("echo_tuple", &W::new().arg().i64(6).str("six").bytes()),
    );
    assert_eq!(v, json!([6, "six"]));
}

/// A tuple a host sends has the run-time type the program expects: its
/// declared tuple type, or under `unknown` the types of its items.
#[test]
fn host_tuples_carry_their_types() {
    let (_g, h) = host();
    // `(int | string, bool)`: member 0 of the union, then the bool.
    let w = W::new().arg().u8(16).u32(0).i64(1).u8(1);
    let v = h.returned(
        "tuple_has_declared_type",
        h.sync("tuple_has_declared_type", &w.bytes()),
    );
    assert_eq!(v, json!(true));
    // Self-described: a tuple of an int and a string.
    let w = W::new().arg().u8(9).u32(2).u8(2).i64(7).u8(4).str("x");
    let v = h.returned(
        "unknown_tuple_has_item_types",
        h.sync("unknown_tuple_has_item_types", &w.bytes()),
    );
    assert_eq!(v, json!(true));
}

/// A host's empty tuple is the unit value, `null`.
#[test]
fn a_hosts_empty_tuple_is_null() {
    let (_g, h) = host();
    let w = W::new().arg().u8(9).u32(0);
    let v = h.returned("echo_unknown", h.sync("echo_unknown", &w.bytes()));
    assert_eq!(v, json!(null));
    // Inside a list too: `[(), 1]`.
    let w = W::new().arg().u8(7).u32(2).u8(9).u32(0).u8(2).i64(1);
    let v = h.returned("echo_unknown", h.sync("echo_unknown", &w.bytes()));
    assert_eq!(v, json!([null, 1]));
    // A union picks its member for `[(), 1]` as it does for `[null, 1]`.
    for unit in [W::new().u8(0), W::new().u8(9).u32(0)] {
        let w = W::new().arg().u8(7).u32(2).bytes();
        let w = [w, unit.bytes(), W::new().u8(2).i64(1).bytes()].concat();
        let v = h.returned("which_nullable", h.sync("which_nullable", &w));
        assert_eq!(v, json!("ints"));
    }
}

#[test]
fn unions_and_unknown_values() {
    let (_g, h) = host();
    let v = h.returned(
        "echo_union",
        h.sync("echo_union", &W::new().arg().u8(2).i64(7).bytes()),
    );
    assert_eq!(v, json!({ "member": 0, "value": 7 }));
    let v = h.returned(
        "echo_union",
        h.sync("echo_union", &W::new().arg().u8(4).str("s").bytes()),
    );
    assert_eq!(v, json!({ "member": 1, "value": "s" }));
    let pid = h.type_id("Person");
    let w = person(W::new().arg().u8(10).u32(pid), "Ada", 1, &[], "x", 2, None);
    let v = h.returned("echo_union", h.sync("echo_union", &w.bytes()));
    assert_eq!(
        v,
        json!({ "member": 2, "value": person_json("Ada", 1, &[], "x", 2, None) })
    );
    // A float is not a member: refused with a clear message.
    let r = h.sync("echo_union", &W::new().arg().u8(3).f64(1.0).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("not one of the union"), "{}", text(&r));

    let v = h.returned("pick", h.sync("pick", &W::new().arg().u8(1).bytes()));
    assert_eq!(v, json!({ "member": 0, "value": 1 }));
    let v = h.returned("pick", h.sync("pick", &W::new().arg().u8(0).bytes()));
    assert_eq!(v, json!({ "member": 1, "value": "one" }));

    // `unknown` both ways: a list holding a map, a bigint, bytes, a tuple, an
    // enum value and a class instance.
    let aid = h.type_id("Address");
    let cid = h.type_id("Color");
    let w = W::new()
        .arg()
        .u8(7)
        .u32(6)
        .u8(8)
        .u32(1)
        .u8(4)
        .str("k")
        .u8(1)
        .u8(1)
        .u8(6)
        .u8(1)
        .blob(&[9])
        .u8(5)
        .blob(&[1, 2])
        .u8(9)
        .u32(2)
        .u8(0)
        .u8(3)
        .f64(0.5)
        .u8(11)
        .u32(cid)
        .u32(2)
        .u8(10)
        .u32(aid)
        .str("Elm")
        .i64(3);
    let v = h.returned("echo_unknown", h.sync("echo_unknown", &w.bytes()));
    assert_eq!(
        v,
        json!([
            { "map": [["k", true]] },
            { "neg": true, "mag": [9] },
            { "bytes": [1, 2] },
            { "tuple": [null, 0.5] },
            { "enum": "Color", "variant": "Blue" },
            { "class": "Address", "fields": { "street": "Elm", "zip": 3 } },
        ])
    );
    let v = h.returned("make_unknown", h.sync("make_unknown", &[]));
    assert_eq!(
        v,
        json!([1, 2.5, true, null, "x",
            { "map": [["n", 1], ["s", "two"], ["c", { "enum": "Color", "variant": "Blue" }]] },
            { "class": "Address", "fields": { "street": "Main", "zip": 7 } }])
    );
}

// ============================================================================
// Arguments the library must refuse
// ============================================================================

#[test]
fn defaults_and_refused_arguments() {
    let (_g, h) = host();
    let v = h.returned(
        "with_default",
        h.sync("with_default", &W::new().arg().i64(1).omit().bytes()),
    );
    assert_eq!(v, json!(11));
    let v = h.returned(
        "with_default",
        h.sync("with_default", &W::new().arg().i64(1).arg().i64(5).bytes()),
    );
    assert_eq!(v, json!(6));

    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("with_default", vec![], "missing required argument `a`"),
        (
            "with_default",
            W::new().omit().omit().bytes(),
            "missing required argument `a`",
        ),
        (
            "with_default",
            W::new().u8(7).bytes(),
            "invalid presence byte",
        ),
        (
            "echo_int",
            W::new().arg().i64(1).u8(0).bytes(),
            "trailing bytes",
        ),
        ("echo_bool", W::new().arg().u8(2).bytes(), "invalid bool"),
        (
            "echo_string",
            W::new().arg().blob(&[0xff, 0xfe]).bytes(),
            "UTF-8",
        ),
        ("echo_color", W::new().arg().u32(3).bytes(), "out of range"),
        (
            "echo_list",
            W::new().arg().u32(u32::MAX).bytes(),
            "larger than the input",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(99).bytes(),
            "unknown value tag",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(10).u32(999).bytes(),
            "unknown type id",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(12).u64(999).u8(0).bytes(),
            "unknown or released handle",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(13).str("X").u32(0).bytes(),
            "not in the export table",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(15).u64(1).bytes(),
            "host function",
        ),
        (
            "echo_opt",
            W::new().arg().u8(2).bytes(),
            "invalid presence byte",
        ),
        (
            "echo_tuple",
            W::new().arg().i64(5).bytes(),
            "input ends early",
        ),
        ("echo_null", W::new().arg().u8(0).bytes(), "trailing bytes"),
    ];
    for (f, args, msg) in cases {
        let r = h.sync(f, &args);
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(
            text(&r).contains(msg),
            "{f}: expected `{msg}` in `{}`",
            text(&r)
        );
    }
    // The argument is named.
    let r = h.sync(
        "echo_person",
        &W::new().arg().str("Ada").i64(1).u32(1).u8(9).bytes(),
    );
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).starts_with("argument `p`: field `tags`"),
        "{}",
        text(&r)
    );
    // The same through the async path.
    let r = h.run("echo_bool", &W::new().arg().u8(9).bytes());
    assert_eq!(r.0, REFUSED);
}

/// Deterministic xorshift for the fuzz test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn random_and_truncated_bytes_never_crash() {
    let (_g, h) = host();
    let valid: Vec<(&str, Vec<u8>)> = vec![
        (
            "echo_person",
            person(W::new().arg(), "Ada", 36, &["a", "b"], "Main", 1, Some("n")).bytes(),
        ),
        (
            "echo_map",
            W::new()
                .arg()
                .u32(2)
                .str("a")
                .i64(1)
                .str("b")
                .i64(2)
                .bytes(),
        ),
        ("echo_tuple", W::new().arg().i64(5).str("five").bytes()),
        ("echo_bigint", W::new().arg().u8(0).blob(&[1, 2, 3]).bytes()),
        (
            "echo_unknown",
            W::new()
                .arg()
                .u8(7)
                .u32(2)
                .u8(4)
                .str("x")
                .u8(8)
                .u32(1)
                .u8(2)
                .i64(1)
                .u8(2)
                .i64(2)
                .bytes(),
        ),
        (
            "list_ou",
            W::new()
                .arg()
                .u32(2)
                .u8(1)
                .u8(16)
                .u32(1)
                .i64(7)
                .u8(0)
                .bytes(),
        ),
    ];
    for (f, bytes) in &valid {
        assert_eq!(h.sync(f, bytes).0, RETURNED, "{f} valid input");
        for cut in 0..bytes.len() {
            let r = h.sync(f, &bytes[..cut]);
            assert_eq!(r.0, REFUSED, "{f} truncated at {cut}: {}", text(&r));
        }
    }
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let names = [
        "echo_person",
        "echo_unknown",
        "echo_union",
        "echo_people",
        "echo_map",
        "echo_bigint",
        "list_ou",
        "u_note_tag",
        "hv_list",
    ];
    for i in 0..3000 {
        let f = names[i % names.len()];
        let mut bytes = if i % 2 == 0 {
            let n = (rng.next() % 64) as usize;
            (0..n).map(|_| rng.next() as u8).collect::<Vec<u8>>()
        } else {
            let (_, b) = &valid[i % valid.len()];
            b.clone()
        };
        if !bytes.is_empty() {
            for _ in 0..=(rng.next() % 4) {
                let at = (rng.next() as usize) % bytes.len();
                bytes[at] = rng.next() as u8;
            }
        }
        let r = h.sync(f, &bytes);
        assert!(r.0 == RETURNED || r.0 == REFUSED, "{f}: status {}", r.0);
    }
}

#[test]
fn depth_limit_and_cycles() {
    let (_g, h) = host();
    let (st, _) = h.sync("deep", &W::new().arg().i64(200).bytes());
    assert_eq!(st, RETURNED);
    let r = h.sync("deep", &W::new().arg().i64(300).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("deeper than 256"), "{}", text(&r));
    let v = h.returned("chain", h.sync("chain", &W::new().arg().i64(100).bytes()));
    assert_eq!(v["label"], "99");
    let r = h.sync("chain", &W::new().arg().i64(1000).bytes());
    assert_eq!(r.0, REFUSED);
    let nested = |n: u32| {
        let mut w = W::new().arg();
        for _ in 0..n {
            w = w.u8(7).u32(1);
        }
        w.u8(0).bytes()
    };
    assert_eq!(h.sync("echo_unknown", &nested(100)).0, RETURNED);
    let r = h.sync("echo_unknown", &nested(300));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("deeper than 256"), "{}", text(&r));
    let r = h.sync("cyclic", &[]);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("cycle"), "{}", text(&r));
}

// ============================================================================
// Thrown values and panics
// ============================================================================

#[test]
fn throw_panic_and_exit() {
    let (_g, h) = host();
    for sync in [true, false] {
        let call = |f: &str, args: Vec<u8>| {
            if sync {
                h.sync(f, &args)
            } else {
                h.run(f, &args)
            }
        };
        let r = call("throws_boom", W::new().arg().i64(42).bytes());
        assert_eq!(r.0, THREW);
        let v = h.dyn_dec(&mut Rd::new(&r.1));
        assert_eq!(v["fields"], json!({ "code": 42, "msg": "kaboom" }), "{v}");
        assert!(v["class"] == "Boom", "{v}");

        let r = call("panics", vec![]);
        assert_eq!(r.0, PANICKED, "{}", text(&r));
        let v = h.dyn_dec(&mut Rd::new(&r.1));
        assert_eq!(v["fields"]["message"], "bad", "{v}");

        let r = call("divide", W::new().arg().i64(1).arg().i64(0).bytes());
        assert_eq!(r.0, PANICKED, "{}", text(&r));

        let r = call("exits", W::new().arg().i64(7).bytes());
        assert_eq!(
            (r.0, &r.1),
            (EXITED, &7i64.to_le_bytes().to_vec()),
            "{}",
            text(&r)
        );
    }
}

/// Runtime panics the native runtime raises as message strings marked as
/// panics reach the host as instances of their `baml.panics` class, with
/// their fields . Strings user code throws cross as
/// thrown strings, whatever they say.
#[test]
fn runtime_panics_are_classes() {
    let (_g, h) = host();
    let panic_of = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, PANICKED, "{f}: {}", text(&r));
        h.dyn_dec(&mut Rd::new(&r.1))
    };
    let v = panic_of("oob", W::new().arg().i64(7).bytes());
    assert_eq!(
        v,
        json!({ "class": "baml.panics.IndexOutOfBounds", "fields": { "index": 7, "length": 3 } })
    );
    let v = panic_of("missing_key", W::new().arg().str("zz").bytes());
    assert_eq!(
        v,
        json!({ "class": "baml.panics.MapKeyNotFound", "fields": { "key": "zz" } })
    );
    let v = panic_of("divide", W::new().arg().i64(1).arg().i64(0).bytes());
    assert_eq!(v["class"], "baml.panics.DivisionByZero", "{v}");
    for msg in [
        "DivisionByZero",
        "StackOverflow: fake",
        "IndexOutOfBounds: index 1 out of range for length 0",
    ] {
        let r = h.sync("throw_str", &W::new().arg().str(msg).bytes());
        assert_eq!(r.0, THREW, "{}", text(&r));
        assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(msg));
    }
}

/// A thrown value is self-describing, in the member form under a throws
/// type with two or more flat members, followed by the BAML stack trace.
#[test]
fn thrown_values_in_the_member_form() {
    let (_g, h) = host();
    let assert_member_with_trace = |bytes: &[u8], expected: Vec<u8>, fn_name: &str| {
        assert!(
            bytes.starts_with(&expected),
            "prefix mismatch:\n  got:  {bytes:?}\n  want: {expected:?}"
        );
        let mut r = Rd::new(&bytes[expected.len()..]);
        let frames = r.u32();
        assert!(frames >= 1, "expected stack trace frames, got {frames}");
        let mut trace = Vec::new();
        for _ in 0..frames {
            trace.push(r.str());
        }
        assert!(
            trace.iter().any(|f| f.contains(fn_name)),
            "expected stack trace to mention `{fn_name}`, got {trace:?}"
        );
        assert!(r.done(), "unexpected trailing bytes: {:?}", &r.b[r.p..]);
    };
    // `optional(union[int, string, bool])`: bool 0, int 1, string 2.
    let r = h.sync("throw_ou", &W::new().arg().u8(1).u8(2).i64(7).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    assert_member_with_trace(&r.1, member(1, W::new().i64(7)), "throw_ou");
    let r = h.sync("throw_ou", &W::new().arg().u8(1).u8(1).u8(1).bytes());
    assert_member_with_trace(&r.1, member(0, W::new().u8(1)), "throw_ou");
    // The members of `string[] | int[]`: a list keeps its element type.
    let throws = &h.func("throw_lists")["throws"]["members"];
    let index_of = |of: &str| {
        throws
            .as_array()
            .unwrap()
            .iter()
            .position(|m| m["of"]["kind"] == of)
            .unwrap_or_else(|| panic!("no {of}[] in {throws}")) as u32
    };
    let r = h.sync("throw_lists", &W::new().arg().u8(1).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    assert_member_with_trace(
        &r.1,
        member(index_of("int"), W::new().u32(0)),
        "throw_lists",
    );
    let r = h.sync("throw_lists", &W::new().arg().u8(0).bytes());
    assert_member_with_trace(
        &r.1,
        member(index_of("string"), W::new().u32(1).str("a")),
        "throw_lists",
    );
}

// ============================================================================
// Unions
// ============================================================================

#[test]
fn union_rule() {
    let (_g, h) = host();
    let one = |f: &str, args: W| h.returned(f, h.sync(f, &args.bytes()));
    assert_eq!(
        one("u_int_float", W::new().arg().u8(2).i64(3)),
        json!({ "member": 0, "value": 3 })
    );
    assert_eq!(
        one("u_float_str", W::new().arg().u8(2).i64(3)),
        json!({ "member": 0, "value": 3.0 })
    );
    assert_eq!(
        one(
            "u_list_str",
            W::new().arg().u8(7).u32(2).u8(2).i64(1).u8(2).i64(2)
        ),
        // `int[] | string` numbers `string` 0, `int[]` 1 (canonical order).
        json!({ "member": 1, "value": [1, 2] })
    );
    assert_eq!(
        one("u_float_unknown", W::new().arg().u8(2).i64(3)),
        json!({ "member": 1, "value": 3 })
    );
    assert_eq!(
        one(
            "u_lists",
            W::new().arg().u8(7).u32(2).u8(2).i64(1).u8(2).i64(2)
        ),
        json!({ "member": 0, "value": [1, 2] })
    );
    assert_eq!(
        one("u_lists", W::new().arg().u8(7).u32(1).u8(3).f64(1.5)),
        json!({ "member": 1, "value": [1.5] })
    );
    assert_eq!(
        one("u_note_tag", dyn_map(W::new().arg(), &[("text", "hi")])),
        json!({ "member": 1, "value": { "text": "hi" } })
    );
    assert_eq!(
        one(
            "u_note_tag",
            dyn_map(W::new().arg(), &[("text", "hi"), ("meta", "m")])
        ),
        json!({ "member": 0, "value": { "text": "hi", "meta": "m" } })
    );
    assert_eq!(
        one("u_color_int", W::new().arg().u8(4).str("Green")),
        // `Color | int` numbers `int` 0, `Color` 1.
        json!({ "member": 1, "value": "Green" })
    );
    assert_eq!(one("u_opts", W::new().arg().u8(0))["value"], Json::Null);
    let r = h.sync("u_amb", &dyn_map(W::new().arg(), &[]).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    let r = h.sync(
        "u_amb",
        &W::new()
            .arg()
            .u8(8)
            .u32(1)
            .u8(4)
            .str("n")
            .u8(2)
            .i64(1)
            .bytes(),
    );
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("fits more than one of"), "{}", text(&r));
    let r = h.sync("u_str_lists", &W::new().arg().u8(7).u32(0).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("fits more than one of"), "{}", text(&r));
    let ub = h.type_id("Ub");
    assert_eq!(
        one("u_amb", W::new().arg().u8(10).u32(ub).i64(5)),
        json!({ "member": 1, "value": { "n": 5 } })
    );
    let r = h.sync(
        "u_note_tag",
        &dyn_map(W::new().arg(), &[("text", "x"), ("zzz", "y")]).bytes(),
    );
    assert_eq!(r.0, REFUSED);
}

#[test]
fn union_rule_follows_the_sdk() {
    let (_g, h) = host();
    let float_of = |i: i64| h.sync("u_float_str", &W::new().arg().u8(2).i64(i).bytes());
    for i in [(1i64 << 53) + 1, i64::MAX, i64::MAX - 1] {
        let r = float_of(i);
        assert_eq!(r.0, REFUSED, "{i}: {}", text(&r));
    }
    for (i, f) in [
        (1i64 << 53, 9_007_199_254_740_992.0),
        (i64::MIN, -9_223_372_036_854_775_808.0),
        (-7, -7.0),
    ] {
        assert_eq!(
            h.returned("u_float_str", float_of(i)),
            json!({ "member": 0, "value": f }),
            "{i}"
        );
    }
    let r = h.sync(
        "u_nat_lists",
        &W::new()
            .arg()
            .u8(7)
            .u32(2)
            .u8(2)
            .i64(1)
            .u8(4)
            .str("a")
            .bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(&r.1[..4], &0u32.to_le_bytes(), "the first member");
    let one = || W::new().arg().u8(7).u32(1).u8(2).i64(1).bytes();
    for f in ["u_fl_is", "u_is_fl", "u_if_fl", "u_fl_if"] {
        let r = h.sync(f, &one());
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(
            text(&r).contains("fits more than one of"),
            "{f}: {}",
            text(&r)
        );
    }
    let r = h.sync("u_is_i", &one());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let r = h.sync(
        "u_if_fl",
        &W::new()
            .arg()
            .u8(7)
            .u32(2)
            .u8(2)
            .i64(1)
            .u8(3)
            .f64(2.5)
            .bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));

    let seq = |tag: u8, n: u32| {
        let mut w = W::new().u8(tag).u32(n);
        for i in 0..n {
            w = w.u8(2).i64(i64::from(i) + 7);
        }
        w
    };
    let member_of = |name: &str, args: Vec<u8>| {
        let r = h.sync(name, &args);
        assert_eq!(r.0, RETURNED, "{name}: {}", text(&r));
        u32::from_le_bytes(r.1[..4].try_into().unwrap())
    };
    let arg = |w: W| {
        let mut a = W::new().arg().bytes();
        a.extend(w.bytes());
        a
    };
    // Member numbers are canonical: the list member is 0 and the tuple 1 in
    // both places, however they are written.
    for (name, list, tuple) in [("u_lt", 0, 1), ("u_tl", 0, 1)] {
        assert_eq!(member_of(name, arg(seq(7, 2))), list, "{name}: [7, 8]");
        assert_eq!(member_of(name, arg(seq(9, 2))), tuple, "{name}: (7, 8)");
        assert_eq!(member_of(name, arg(seq(7, 3))), list, "{name}: [7, 8, 9]");
        assert_eq!(member_of(name, arg(seq(9, 3))), list, "{name}: (7, 8, 9)");
    }
    assert_eq!(member_of("u_lt_field", arg(seq(7, 2))), 0, "field [7, 8]");
    assert_eq!(member_of("u_lt_field", arg(seq(9, 2))), 1, "field (7, 8)");
    let mut elems = W::new().arg().u32(2).bytes();
    elems.extend(seq(7, 2).bytes());
    elems.extend(seq(9, 2).bytes());
    let r = h.sync("u_lt_elems", &elems);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(&r.1[4..8], &0u32.to_le_bytes(), "element [7, 8]");
    assert_eq!(
        &r.1[8 + 4 + 16..8 + 4 + 16 + 4],
        &1u32.to_le_bytes(),
        "element (7, 8)"
    );
}

#[test]
fn nested_unions_and_optionals_cross_flat() {
    let (_g, h) = host();
    let i7 = 7i64.to_le_bytes();
    let returned = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        r.1
    };
    let cat = |parts: &[&[u8]]| parts.concat();
    let out = returned("opt_union", cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &i7]));
    assert_eq!(out, cat(&[&[1], &0u32.to_le_bytes(), &i7]));
    assert_eq!(returned("opt_union", vec![1, 0]), vec![0]);
    // `optional(union[int, string, bool])`, canonical numbers: bool 0, int
    // 1, string 2.
    for f in ["union_opt_member", "alias_ou"] {
        assert_eq!(
            returned(f, cat(&[&[1, 1, 16], &1u32.to_le_bytes(), &i7])),
            cat(&[&[1], &1u32.to_le_bytes(), &i7])
        );
        // Self-describing.
        assert_eq!(
            returned(f, cat(&[&[1, 1, 2], &i7])),
            cat(&[&[1], &1u32.to_le_bytes(), &i7])
        );
        let s = cat(&[&[1, 1, 16], &2u32.to_le_bytes(), &1u32.to_le_bytes(), b"a"]);
        assert_eq!(
            returned(f, s),
            cat(&[&[1], &2u32.to_le_bytes(), &1u32.to_le_bytes(), b"a"])
        );
        assert_eq!(
            returned(f, cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &[1]])),
            cat(&[&[1], &0u32.to_le_bytes(), &[1]])
        );
        assert_eq!(
            returned(f, cat(&[&[1, 1, 1, 1]])),
            cat(&[&[1], &0u32.to_le_bytes(), &[1]])
        );
        assert_eq!(returned(f, vec![1, 0]), vec![0]);
        let nested = cat(&[
            &[1, 1, 16],
            &1u32.to_le_bytes(),
            &[16],
            &0u32.to_le_bytes(),
            &i7,
        ]);
        let r = h.sync(f, &nested);
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        let r = h.sync(f, &cat(&[&[1, 1, 16], &3u32.to_le_bytes(), &[1]]));
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(text(&r).contains("does not exist"), "{}", text(&r));
    }
    let out = returned("holds_ou", cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &[0]]));
    assert_eq!(out, cat(&[&[1], &0u32.to_le_bytes(), &[0]]));
    let args = cat(&[
        &[1],
        &3u32.to_le_bytes(),
        &[1, 16],
        &1u32.to_le_bytes(),
        &i7,
        &[1, 16],
        &0u32.to_le_bytes(),
        &[1],
        &[0],
    ]);
    let expected = cat(&[
        &3u32.to_le_bytes(),
        &[1],
        &1u32.to_le_bytes(),
        &i7,
        &[1],
        &0u32.to_le_bytes(),
        &[1],
        &[0],
    ]);
    assert_eq!(returned("list_ou", args), expected);
    // `(int | bool)? | bool` is `optional(union[int, bool])`: `bool` once
    // (canonical numbers: bool 0, int 1).
    assert_eq!(
        returned("dup_member", vec![1, 1, 1, 1]),
        cat(&[&[1], &0u32.to_le_bytes(), &[1]])
    );
    // `A1 | bool` (`union[int, bool]`, no null; bool 0, int 1).
    assert_eq!(
        returned("alias_dup", cat(&[&[1, 2], &i7])),
        cat(&[&1u32.to_le_bytes(), &i7])
    );
    assert_eq!(
        returned("alias_dup", vec![1, 1, 1]),
        cat(&[&0u32.to_le_bytes(), &[1]])
    );
    // `((bool | null) | int) | bool` is `optional(union[bool, int])`.
    assert_eq!(
        returned("null_nested", vec![1, 1, 1, 1]),
        cat(&[&[1], &0u32.to_le_bytes(), &[1]])
    );
    assert_eq!(
        returned("null_nested", cat(&[&[1, 1, 2], &i7])),
        cat(&[&[1], &1u32.to_le_bytes(), &i7])
    );
    assert_eq!(returned("null_nested", vec![1, 0]), vec![0]);
}

#[test]
fn union_member_index_form() {
    let (_g, h) = host();
    let r = h.sync("echo_lists", &W::new().arg().u8(7).u32(0).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).starts_with(
            "argument `x`: list of length 0 fits more than one of string[] | int[]; the host \
             names the member it means with tag 16"
        ),
        "{}",
        text(&r)
    );
    // `string[] | int[]` numbers its members canonically: `int[]` 0,
    // `string[]` 1.
    let r = h.sync("echo_lists", &W::new().arg().u8(16).u32(0).u32(0).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    // An empty `int[]` stays an `int[]`: the result names member 0.
    assert_eq!(r.1, [&0u32.to_le_bytes()[..], &0u32.to_le_bytes()].concat());
    let r = h.sync(
        "echo_lists",
        &W::new().arg().u8(16).u32(0).u32(2).i64(4).i64(5).bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        [
            &0u32.to_le_bytes()[..],
            &2u32.to_le_bytes(),
            &4i64.to_le_bytes(),
            &5i64.to_le_bytes()
        ]
        .concat()
    );
    let r = h.sync("echo_lists", &W::new().arg().u8(16).u32(5).u32(0).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("does not exist"), "{}", text(&r));
    // Only where the declared type is a union.
    let r = h.sync("echo_unknown", &W::new().arg().u8(16).u32(0).i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
}

#[test]
fn member_form_inside_a_union_member() {
    let (_g, h) = host();
    let id = h.type_id("Cm");
    let args = W::new().arg().u8(10).u32(id).u8(16).u32(0).i64(7).bytes();
    let r = h.sync("u_cm", &args);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let plain = W::new().arg().u8(10).u32(id).u8(2).i64(7).bytes();
    assert_eq!(h.sync("u_cm", &plain).1, r.1);
}

/// Lists and maps keep the element types they were built under, so a union
/// result names the member of the value's run-time type.
#[test]
fn union_results_name_the_run_time_member() {
    let (_g, h) = host();
    let ints = |w: W| w.u32(2).i64(1).i64(2);
    let opt_ints = |w: W| w.u32(2).u8(1).i64(1).u8(1).i64(2);
    let v = h.returned(
        "rt_lists",
        h.sync("rt_lists", &member_arg(0, ints(W::new()))),
    );
    assert_eq!(v["member"], 0, "{v}");
    let v = h.returned(
        "rt_lists",
        h.sync("rt_lists", &member_arg(1, opt_ints(W::new()))),
    );
    assert_eq!(v, json!({ "member": 1, "value": [1, 2] }));
    let v = h.returned(
        "rt_lists",
        h.sync("rt_lists", &member_arg(1, W::new().u32(0))),
    );
    assert_eq!(v, json!({ "member": 1, "value": [] }));
    let v = h.returned(
        "rt_lists",
        h.sync(
            "rt_lists",
            &W::new()
                .arg()
                .u8(7)
                .u32(2)
                .u8(2)
                .i64(1)
                .u8(2)
                .i64(2)
                .bytes(),
        ),
    );
    assert_eq!(v["member"], 0, "{v}");
    let entry = |w: W| w.u32(1).str("k").i64(3);
    let opt_entry = |w: W| w.u32(1).str("k").u8(1).i64(3);
    let v = h.returned(
        "rt_maps",
        h.sync("rt_maps", &member_arg(0, entry(W::new()))),
    );
    assert_eq!(v["member"], 0, "{v}");
    let v = h.returned(
        "rt_maps",
        h.sync("rt_maps", &member_arg(1, opt_entry(W::new()))),
    );
    assert_eq!(v, json!({ "member": 1, "value": [["k", 3]] }));
    let v = h.returned("rt_built", h.sync("rt_built", &[]));
    assert_eq!(v, json!({ "member": 1, "value": [1, 2] }));
}

#[test]
fn big_bigint_literals() {
    let (_g, h) = host();
    let v = h.returned("big_lit", h.sync("big_lit", &[]));
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 128] }),
        "{v}"
    );
    let v = h.returned("big_neg_lit", h.sync("big_neg_lit", &[]));
    let mut mag = vec![255u8; 15];
    mag.push(127);
    assert_eq!(v, json!({ "neg": true, "mag": mag }), "{v}");
}

#[test]
fn bigint_literal_types() {
    let (_g, h) = host();
    assert_eq!(
        h.func("lit_big")["returns"],
        json!({ "kind": "literal", "value": "5", "bigint": true })
    );
    let big = |n: u8| W::new().arg().u8(0).blob(&[n]).bytes();
    let r = h.sync("lit_big", &big(5));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, [&[0u8][..], &1u32.to_le_bytes(), &[5]].concat());
    let r = h.sync("lit_big", &big(6));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("expected the literal 5n"), "{}", text(&r));
    let r = h.sync("pick_big", &W::new().arg().u8(0).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        [&1u32.to_le_bytes()[..], &[0], &1u32.to_le_bytes(), &[2]].concat()
    );
}

// ============================================================================
// Handles
// ============================================================================

/// The shortest little-endian magnitude of `n`.
fn mag(n: u64) -> Vec<u8> {
    let mut m = n.to_le_bytes().to_vec();
    while m.last() == Some(&0) {
        m.pop();
    }
    m
}

fn handle_of(v: &Json) -> u64 {
    v["handle"]
        .as_u64()
        .unwrap_or_else(|| panic!("no handle in {v}"))
}

/// A Rust-backed object (`rust class`: a cancel token) crosses as a handle:
/// a handle names the same object every time it is passed back, a released
/// or stale handle is refused, a new object gets a new handle, ids are not
/// reused.
#[test]
fn opaque_objects_cross_as_handles() {
    let (_g, h) = host();
    let before = h.stats()["handles"].as_u64().unwrap();
    let cancelled = |x: u64, how: &str| {
        let args = W::new().arg().u64(x).bytes();
        let r = if how == "async" {
            h.run("tok_cancelled", &args)
        } else {
            h.sync("tok_cancelled", &args)
        };
        h.returned("tok_cancelled", r)
    };
    let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
    assert_ne!(d, 0);
    assert_eq!(h.stats()["handles"].as_u64().unwrap(), before + 1);
    for _ in 0..3 {
        assert_eq!(cancelled(d, "sync"), json!(false));
    }
    // The same through the async path (bytes accepted, read on a worker).
    assert_eq!(cancelled(d, "async"), json!(false));
    // Two returns of objects: two handles.
    let d2 = handle_of(&h.returned("tok", h.sync("tok", &[])));
    assert_ne!(d, d2);
    // Handles in a list result, each naming its own object (the odd ones
    // are cancelled).
    let v = h.returned("toks", h.sync("toks", &W::new().arg().i64(3).bytes()));
    let hs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(hs.len(), 3);
    for (i, &x) in hs.iter().enumerate() {
        assert_eq!(cancelled(x, "sync"), json!(i % 2 == 1), "token {i}");
        assert_eq!(h.release(x), OK);
    }
    // Release: refused afterwards, and a second release is refused.
    assert_eq!(h.release(d2), OK);
    assert_eq!(h.release(d2), UNKNOWN_HANDLE);
    let r = h.sync("tok_cancelled", &W::new().arg().u64(d2).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("unknown or released handle"),
        "{}",
        text(&r)
    );
    // A new object reuses the slot under a new id; the old id stays dead.
    let d3 = handle_of(&h.returned("tok", h.sync("tok", &[])));
    assert_ne!(d3, d2);
    assert_eq!(
        h.sync("tok_cancelled", &W::new().arg().u64(d2).bytes()).0,
        REFUSED
    );
    // A handle that names another class is refused.
    let r = h.sync("echo_person", &W::new().arg().u64(d3).bytes());
    assert_eq!(r.0, REFUSED);
    // In `unknown`: tag 10 with the type id and the handle (a listed
    // opaque class), and a tag 12 handle is taken back.
    let v = h.returned("token_unknown", h.sync("token_unknown", &[]));
    let d4 = handle_of(&v);
    assert_eq!(v["class"], "baml.spawn.CancelToken", "{v}");
    let v = h.returned(
        "echo_unknown",
        h.sync("echo_unknown", &W::new().arg().u8(12).u64(d4).u8(2).bytes()),
    );
    let d5 = handle_of(&v);
    assert_eq!(d4, d5, "the same object comes back under the same id");
    assert_eq!(cancelled(d5, "sync"), json!(false));
    // Two crossings of `d4`: two counts.
    for x in [d, d3, d4, d5] {
        assert_eq!(h.release(x), OK);
    }
    assert_eq!(h.stats()["handles"].as_u64().unwrap(), before);
}

/// Many handles at once survive collections (the table is a GC root).
#[test]
fn many_handles_survive_collections() {
    let (_g, h) = host();
    let v = h.returned("toks", h.sync("toks", &W::new().arg().i64(500).bytes()));
    let hs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    // Churn: allocations in between (more collections under GC stress).
    for i in 0..50 {
        let _ = h.sync("chain", &W::new().arg().i64(50 + i).bytes());
    }
    for (i, &x) in hs.iter().enumerate().step_by(37) {
        let v = h.returned(
            "tok_cancelled",
            h.sync("tok_cancelled", &W::new().arg().u64(x).bytes()),
        );
        assert_eq!(v, json!(i % 2 == 1), "handle {i}");
    }
    for &x in &hs {
        assert_eq!(h.release(x), OK);
    }
}

// ============================================================================
// Host values
// ============================================================================

/// A host value crosses as tag 17 and its token in every position, and the
/// token the library hands back is the one the host sent.
#[test]
fn host_values_cross_in_every_position() {
    let (_g, h) = host();
    let r = h.sync("hv_echo", &W::new().arg().u8(17).u64(77).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, W::new().u8(17).u64(77).bytes());
    let r = h.sync(
        "hv_list",
        &W::new()
            .arg()
            .u32(3)
            .u8(17)
            .u64(1)
            .u8(17)
            .u64(2)
            .u8(17)
            .u64(1)
            .bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        W::new()
            .u32(3)
            .u8(17)
            .u64(1)
            .u8(17)
            .u64(2)
            .u8(17)
            .u64(1)
            .bytes()
    );
    let r = h.sync("hv_opt", &W::new().arg().u8(1).u8(17).u64(5).bytes());
    assert_eq!(r.1, W::new().u8(1).u8(17).u64(5).bytes());
    let r = h.sync("hv_opt", &W::new().arg().u8(0).bytes());
    assert_eq!(r.1, vec![0]);
    let r = h.sync(
        "hv_count",
        &W::new().arg().u32(2).u8(17).u64(5).u8(17).u64(6).bytes(),
    );
    assert_eq!(r.1, 2i64.to_le_bytes());
    // Inside `unknown`: tag 17 both ways.
    let r = h.sync(
        "echo_unknown",
        &W::new()
            .arg()
            .u8(7)
            .u32(2)
            .u8(17)
            .u64(9)
            .u8(2)
            .i64(1)
            .bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        W::new().u8(7).u32(2).u8(17).u64(9).u8(2).i64(1).bytes()
    );
    // Async.
    let r = h.run("hv_echo", &W::new().arg().u8(17).u64(78).bytes());
    assert_eq!(r.1, W::new().u8(17).u64(78).bytes());
    // Refused: another tag where a host value is declared; tag 10 for the class.
    let r = h.sync("hv_echo", &W::new().arg().u8(2).i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("expected a host value"), "{}", text(&r));
    let hv = h.type_id("baml.host.Value");
    let r = h.sync(
        "echo_unknown",
        &W::new().arg().u8(10).u32(hv).u64(1).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Many host values across collections keep their tokens.
    let mut w = W::new().arg().u32(300);
    for t in 0..300u64 {
        w = w.u8(17).u64(1000 + t);
    }
    let r = h.sync("hv_list", &w.bytes());
    let mut want = W::new().u32(300);
    for t in 0..300u64 {
        want = want.u8(17).u64(1000 + t);
    }
    assert_eq!(r.1, want.bytes());
}

// ============================================================================
// Generic class instances
// ============================================================================

/// A generic instance BAML built reaches a host through `unknown`, its
/// fields self-describing.
#[test]
fn generic_instances_are_read() {
    let (_g, h) = host();
    let v = h.returned("box_int", h.sync("box_int", &W::new().arg().i64(5).bytes()));
    assert_eq!(v["fields"], json!({ "value": 5 }), "{v}");
}

/// Scanner against decoder on mixed buffers: every accepted call runs the
/// debug cross check; these put tokens and handles at every depth the
/// self-describing form reaches.
#[test]
fn scanner_agrees_with_the_decoder() {
    let (_g, h) = host();
    let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
    let w = W::new()
        .arg()
        .u8(7)
        .u32(5)
        .u8(17)
        .u64(1)
        .u8(12)
        .u64(d)
        .u8(2)
        .u8(8)
        .u32(1)
        .u8(4)
        .str("k")
        .u8(17)
        .u64(2)
        .u8(9)
        .u32(1)
        .u8(17)
        .u64(3)
        .u8(9)
        .u32(2)
        .u8(12)
        .u64(d)
        .u8(2)
        .u8(17)
        .u64(4);
    let r = h.sync("echo_unknown", &w.bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    // Typed positions: a list of host values in a member form.
    let r = h.sync(
        "list_ou",
        &W::new().arg().u32(1).u8(1).u8(16).u32(2).str("x").bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(h.release(d), OK);
}

// ============================================================================
// Generic class instances with their type arguments
// ============================================================================

/// A generic instance as a whole result: its fields in the typed form
/// (self-describing where the field's type is a parameter the skeleton's
/// types erase).
#[test]
fn generic_instance_results() {
    let (_g, h) = host();
    let r = h.sync("box_of", &W::new().arg().i64(5).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert!(r.1.ends_with(&5i64.to_le_bytes()), "{:?}", r.1);
}

/// A host builds a generic instance under an instantiated parameter type
/// (`Box<int>`): the library allocates it with its type arguments.
#[test]
fn generic_instances_are_built_with_their_type_arguments() {
    let (_g, h) = host();
    let r = h.sync("unbox", &W::new().arg().i64(41).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, 41i64.to_le_bytes());
    let r = h.sync("box_of", &W::new().arg().i64(5).bytes());
    assert_eq!(r.1, 5i64.to_le_bytes());
}

// ============================================================================
// Host replies (host functions need task switching)
// ============================================================================

/// Starts `name(host fn 77, rest...)`, answers its one host call with
/// `(status, reply)`, and returns how the call ended.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn one_host_call(h: &H, name: &str, rest: &[u8], status: u32, reply: &[u8]) -> (u32, Vec<u8>) {
    let mut args = W::new().arg().u8(1).u64(77).bytes();
    args.extend_from_slice(rest);
    let id = h.s.start_call(name, &args);
    // Drop notices (kinds 3 and 5) of earlier calls can come first.
    let next = || loop {
        let (ev, bytes) =
            h.s.next_event(std::time::Duration::from_secs(10))
                .expect("an event");
        if ev.kind != 3 && ev.kind != 5 {
            return (ev, bytes);
        }
    };
    let (ev, _) = next();
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 77));
    let rc = unsafe { (h.s.api.host_reply)(ev.reply, status, reply.as_ptr(), reply.len()) };
    assert_eq!(rc, OK);
    let (ev, bytes) = next();
    assert_eq!((ev.kind, ev.call), (EVENT_FINISHED, id));
    (ev.status, bytes)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_reply_statuses() {
    let (_g, h) = host();
    let x = W::new().arg().i64(20).bytes();
    // Returned.
    let r = one_host_call(&h, "cb_apply", &x, 0, &W::new().u8(2).i64(41).bytes());
    assert_eq!(r, (RETURNED, 41i64.to_le_bytes().to_vec()));
    // A panic: a string, raised marked as a panic (no ordinary catch takes it).
    let boom = W::new().u8(4).str("boom").bytes();
    let r = one_host_call(&h, "cb_apply", &x, 3, &boom);
    assert_eq!(r, (PANICKED, boom.clone()));
    let r = one_host_call(&h, "cb_catch", &[], 3, &boom);
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    // A runtime panic in the tag 13 form the library reports it in passes
    // back unchanged.
    let dbz = W::new()
        .u8(13)
        .str("baml.panics.DivisionByZero")
        .u32(0)
        .bytes();
    let r = one_host_call(&h, "cb_apply", &x, 3, &dbz);
    assert_eq!(r, (PANICKED, dbz));
    let oob = W::new()
        .u8(13)
        .str("baml.panics.IndexOutOfBounds")
        .u32(2)
        .str("index")
        .u8(2)
        .i64(4)
        .str("length")
        .u8(2)
        .i64(1)
        .bytes();
    let r = one_host_call(&h, "cb_apply", &x, 3, &oob);
    // The class is listed (a program with function types keeps the
    // `baml.panics` classes): it comes back as tag 10.
    let id = h.type_id("baml.panics.IndexOutOfBounds");
    assert_eq!(r, (PANICKED, W::new().u8(10).u32(id).i64(4).i64(1).bytes()));
    let r = one_host_call(&h, "cb_apply", &x, 3, &r.1);
    assert_eq!(r, (PANICKED, W::new().u8(10).u32(id).i64(4).i64(1).bytes()));
    // A panic that is neither a string nor a `baml.panics` instance, an
    // unknown status, or bytes that do not parse: never given to BAML code.
    let pid = h.type_id("Person");
    let p = person(W::new().u8(10).u32(pid), "A", 1, &[], "s", 1, None).bytes();
    let r = one_host_call(&h, "cb_apply", &x, 3, &p);
    assert_ne!(r.0, RETURNED);
    assert!(
        text(&r).contains("a panic must be a string"),
        "{}",
        text(&r)
    );
    let r = one_host_call(&h, "cb_apply", &x, 9, &[]);
    assert_ne!(r.0, RETURNED);
    assert!(text(&r).contains("unknown status 9"), "{}", text(&r));
    let r = one_host_call(&h, "cb_apply", &x, 0, &[2, 1]);
    assert_ne!(r.0, RETURNED);
    assert!(text(&r).contains("input ends early"), "{}", text(&r));
    // Each ends the call Panicked, naming the host function.
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    assert!(text(&r).contains("host function 77: "), "{}", text(&r));
}

/// A thrown reply reaches BAML code, which catches it. The skeleton's
/// function types say `throws never` for a type written without a throws
/// clause (it should be `unknown`), so the throw is a contract violation.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_reply_threw_is_caught() {
    let (_g, h) = host();
    let r = one_host_call(&h, "cb_catch", &[], 1, &W::new().u8(4).str("s").bytes());
    assert_eq!(r, (RETURNED, W::new().str("caught").bytes()));
}

/// A contract violation is a `baml.panics.HostContractViolation` instance.
/// The class is in the binary only when pack keeps the `baml.panics`
/// classes for a program with function types (the export plan);
/// until then the library raises the violation as a panic string.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn contract_violations_are_instances() {
    let (_g, h) = host();
    let x = W::new().arg().i64(20).bytes();
    let r = one_host_call(&h, "cb_apply", &x, 0, &[2, 1]);
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(v["class"], "baml.panics.HostContractViolation", "{v}");
    assert!(
        v["fields"]["message"]
            .as_str()
            .unwrap()
            .starts_with("host function 77: "),
        "{v}"
    );
    assert_eq!(v["fields"]["class_name"], Json::Null, "{v}");
}

/// Several tasks at once, each making repeated host calls and keeping every
/// answer. While one task waits for its reply, the others allocate (under
/// `BAML_GC_STRESS` every allocation collects), so the waiting task's
/// compiled caller frame must be walked: its closure moves. Each call checks
/// every value it got back.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn concurrent_host_calls_survive_collections() {
    const CALLS: u64 = 4;
    const N: i64 = 40;
    let (_g, h) = host();
    let mut ids = Vec::new();
    for c in 0..CALLS {
        let args = W::new().arg().u8(1).u64(100 + c).arg().i64(N).bytes();
        ids.push(h.s.start_call("cb_many", &args));
    }
    let mut done = std::collections::HashMap::new();
    while done.len() < ids.len() {
        let (ev, bytes) =
            h.s.next_event(std::time::Duration::from_secs(60))
                .expect("an event");
        match ev.kind {
            EVENT_HOST_CALL => {
                // `u32` count 1, tag 2, the int.
                let mut r = Rd::new(&bytes);
                assert_eq!((r.u32(), r.u8()), (1, 2));
                let x = r.i64();
                let reply = W::new().u8(2).i64(x * 1000 + ev.host_fn as i64).bytes();
                let rc = unsafe { (h.s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) };
                assert_eq!(rc, OK);
            }
            EVENT_FINISHED => {
                done.insert(ev.call, (ev.status, bytes));
            }
            _ => {}
        }
    }
    for (c, id) in ids.iter().enumerate() {
        let (status, bytes) = &done[id];
        assert_eq!(*status, RETURNED, "{}", String::from_utf8_lossy(bytes));
        let mut want = W::new().u32(N as u32);
        for i in 0..N {
            want = want.i64(i * 1000 + 100 + c as i64);
        }
        assert_eq!(bytes, &want.bytes(), "call {c}");
    }
}

/// A Rust-backed object the runtime made (a `CancelToken`), not a host
/// value, crosses as a handle: inside `unknown` (tag 10, its type id, the
/// handle), and as a host function's argument and result, where the host
/// sends the same object back. (Reading such an object as a host value
/// crashed the library: a host value is decided by its class.)
#[test]
fn runtime_rust_objects_cross_as_handles() {
    let (_g, h) = host();
    let r = h.sync("token_unknown", &[]);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(v["class"], "baml.spawn.CancelToken", "{v}");
    assert_eq!(h.release(handle_of(&v)), OK);
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let id =
            h.s.start_call("cb_token", &W::new().arg().u8(1).u64(90).bytes());
        let (ev, bytes) = h.next_event();
        assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 90));
        let mut r = Rd::new(&bytes);
        assert_eq!((r.u32(), r.u8()), (1, 10));
        let tid = r.u32();
        let handle = r.u64();
        assert!(r.done());
        assert_eq!(tid, h.type_id("baml.spawn.CancelToken"));
        // The same object back, by its handle.
        let reply = W::new().u8(10).u32(tid).u64(handle).bytes();
        let rc = unsafe { (h.s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) };
        assert_eq!(rc, OK);
        let (ev, bytes) = h.next_event();
        assert_eq!(
            (ev.kind, ev.status),
            (EVENT_FINISHED, RETURNED),
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(
            bytes,
            vec![1],
            "the token cancelled through the handle is the same object"
        );
        assert_eq!(h.release(handle), OK);
    }
}

// ============================================================================
// Depth: 256 levels on every path, never a crash
// ============================================================================

/// `k` self-describing lists around an int: `k + 1` levels.
fn nested_list(k: usize) -> Vec<u8> {
    let mut w = W::new();
    for _ in 0..k {
        w = w.u8(7).u32(1);
    }
    w.u8(2).i64(1).bytes()
}

/// `k` self-describing maps (`{"k": ...}`) around an int: `k + 1` levels.
fn nested_map(k: usize) -> Vec<u8> {
    let mut w = W::new();
    for _ in 0..k {
        w = w.u8(8).u32(1).u8(4).str("k");
    }
    w.u8(2).i64(1).bytes()
}

/// A chain of `n` `Node`s in the typed form (each node is two levels: the
/// instance and the inner value of its optional `next`).
fn node_chain(n: usize) -> Vec<u8> {
    let mut w = W::new();
    for i in 0..n {
        w = w.str("n").u8(u8::from(i + 1 < n));
    }
    w.bytes()
}

fn arg_of(bytes: &[u8]) -> Vec<u8> {
    let mut a = vec![1];
    a.extend_from_slice(bytes);
    a
}

fn assert_deep_refused(r: &(u32, Vec<u8>), what: &str) {
    assert_ne!(r.0, RETURNED, "{what}");
    assert!(text(r).contains("deeper than 256"), "{what}: {}", text(r));
}

/// Arguments nested to the limit decode, one level more is refused with the
/// depth message: on the inline sync path and on the async path (decoded on
/// the call's task, whose stack is small), in every container kind, and the
/// result as deep is encoded back.
#[test]
fn values_at_the_depth_limit_on_every_path() {
    let (_g, h) = host();
    let nid = h.type_id("Node");
    let cases: Vec<(&str, Vec<u8>, Vec<u8>)> = vec![
        ("echo_unknown", nested_list(255), nested_list(256)),
        ("echo_unknown", nested_map(255), nested_map(256)),
        (
            "echo_unknown",
            [vec![10], nid.to_le_bytes().to_vec(), node_chain(128)].concat(),
            [vec![10], nid.to_le_bytes().to_vec(), node_chain(129)].concat(),
        ),
        ("echo_node", node_chain(128), node_chain(129)),
        // A union or optional in a typed position counts one level itself
        // (README, Conventions): one list fewer reaches the limit.
        ("echo_tree", nested_list(254), nested_list(255)),
        (
            "echo_json",
            [vec![1], nested_list(254)].concat(),
            [vec![1], nested_list(255)].concat(),
        ),
    ];
    for (f, ok, deep) in &cases {
        for sync in [true, false] {
            let call = |b: &[u8]| {
                if sync {
                    h.sync(f, &arg_of(b))
                } else {
                    h.run(f, &arg_of(b))
                }
            };
            let r = call(ok);
            assert_eq!(r.0, RETURNED, "{f} sync={sync}: {}", text(&r));
            // The result is the same value, encoded as deep.
            if *f == "echo_unknown" || *f == "echo_node" {
                assert_eq!(&r.1, ok, "{f} sync={sync}");
            }
            assert_deep_refused(&call(deep), &format!("{f} sync={sync}"));
        }
    }
    // A result BAML built that deep: `deep(n)` is `n` lists around 0.
    for sync in [true, false] {
        let call = |n: i64| {
            let a = W::new().arg().i64(n).bytes();
            if sync {
                h.sync("deep", &a)
            } else {
                h.run("deep", &a)
            }
        };
        let r = call(255);
        assert_eq!(r.0, RETURNED, "deep(255) sync={sync}: {}", text(&r));
        assert_eq!(
            r.1,
            [
                nested_list(255)[..255 * 5].to_vec(),
                vec![2],
                0i64.to_le_bytes().to_vec()
            ]
            .concat()
        );
        assert_deep_refused(&call(256), &format!("deep(256) sync={sync}"));
    }
}

/// A host function's reply nested to the limit decodes on the waiting
/// task's (small) stack, and the call's result as deep is encoded there;
/// one level more is a contract violation naming the depth.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_replies_at_the_depth_limit() {
    let (_g, h) = host();
    for f in ["cb_unknown", "cb_json"] {
        // `json` is an optional union: it counts one level itself.
        let limit = if f == "cb_json" { 254 } else { 255 };
        for (k, ok) in [(limit, true), (limit + 1, false), (limit - 1, true)] {
            for maps in [false, true] {
                let reply = if maps { nested_map(k) } else { nested_list(k) };
                let r = one_host_call(&h, f, &[], 0, &reply);
                if ok {
                    assert_eq!(r.0, RETURNED, "{f} {k} maps={maps}: {}", text(&r));
                    if f == "cb_unknown" {
                        assert_eq!(r.1, reply, "{f} {k} maps={maps}");
                    }
                } else {
                    assert_eq!(r.0, PANICKED, "{f} {k} maps={maps}: {}", text(&r));
                    assert!(text(&r).contains("deeper than 256"), "{}", text(&r));
                }
            }
        }
    }
}

// ============================================================================
// json: a value is checked against json at every depth
// ============================================================================

/// `v` (self-describing) inside `k` self-describing lists.
fn in_lists(k: usize, v: &[u8]) -> Vec<u8> {
    let mut w = W::new();
    for _ in 0..k {
        w = w.u8(7).u32(1);
    }
    let mut b = w.bytes();
    b.extend_from_slice(v);
    b
}

/// The json values that are accepted, self-describing.
fn json_ok_values() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("null", vec![0]),
        ("bool", W::new().u8(1).u8(1).bytes()),
        ("int", W::new().u8(2).i64(7).bytes()),
        ("bigint", W::new().u8(6).u8(0).blob(&[9]).bytes()),
        ("float", W::new().u8(3).f64(1.5).bytes()),
        ("string", W::new().u8(4).str("s").bytes()),
        ("list", W::new().u8(7).u32(1).u8(2).i64(1).bytes()),
        (
            "map",
            W::new().u8(8).u32(1).u8(4).str("k").u8(2).i64(1).bytes(),
        ),
    ]
}

/// Values that are not json, self-describing.
fn json_bad_values(h: &H) -> Vec<(&'static str, Vec<u8>)> {
    let aid = h.type_id("Address");
    vec![
        (
            "a map with an int key",
            W::new().u8(8).u32(1).u8(2).i64(1).u8(2).i64(1).bytes(),
        ),
        ("a tuple", W::new().u8(9).u32(1).u8(2).i64(1).bytes()),
        ("bytes", W::new().u8(5).blob(&[1]).bytes()),
        (
            "an instance",
            W::new().u8(10).u32(aid).str("Elm").i64(3).bytes(),
        ),
        ("a host value", W::new().u8(17).u64(5).bytes()),
    ]
}

/// The typed form of a json argument: the presence byte of its optional,
/// then the value self-describing (null is the absent optional).
fn json_arg(v: &[u8]) -> Vec<u8> {
    if v == [0] {
        return vec![1, 0];
    }
    let mut a = vec![1, 1];
    a.extend_from_slice(v);
    a
}

#[test]
fn json_values_are_checked_at_every_depth() {
    let (_g, h) = host();
    for depth in [0usize, 1, 3] {
        for (what, v) in json_ok_values() {
            let r = h.sync("echo_json", &json_arg(&in_lists(depth, &v)));
            assert_eq!(r.0, RETURNED, "{what} at depth {depth}: {}", text(&r));
        }
        for (what, v) in json_bad_values(&h) {
            let r = h.sync("echo_json", &json_arg(&in_lists(depth, &v)));
            assert_eq!(r.0, REFUSED, "{what} at depth {depth} was accepted");
        }
    }
    // The message names what was wrong.
    let r = h.sync(
        "echo_json",
        &json_arg(&in_lists(1, &json_bad_values(&h)[1].1)),
    );
    assert!(
        text(&r).contains("[0]: a tuple is not a `baml.json.json` value"),
        "{}",
        text(&r)
    );
    let r = h.sync(
        "echo_json",
        &json_arg(&in_lists(3, &json_bad_values(&h)[0].1)),
    );
    assert!(text(&r).contains("map key 0"), "{}", text(&r));
}

/// The same checks for a json value a function value receives (target
/// kind 1) and, where tasks switch, for a host function's json result.
#[test]
fn json_values_are_checked_in_function_values_and_replies() {
    let (_g, h) = host();
    let f = handle_of(&h.returned("make_jfn", h.sync("make_jfn", &[])));
    let call = |v: &[u8]| {
        let mut args = W::new().u32(1).bytes();
        args.extend_from_slice(v);
        let mut out = vec![0u8; 1 << 16];
        let mut r = LibResult::default();
        let rc = unsafe {
            (h.s.api.call_sync)(
                1,
                f,
                args.as_ptr(),
                args.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut r,
            )
        };
        assert_eq!(rc, OK);
        out.truncate(r.len as usize);
        (r.status, out)
    };
    for depth in [0usize, 1, 3] {
        for (what, v) in json_ok_values() {
            let r = call(&in_lists(depth, &v));
            assert_eq!(
                r.0,
                RETURNED,
                "function value: {what} at depth {depth}: {}",
                text(&r)
            );
        }
        for (what, v) in json_bad_values(&h) {
            let r = call(&in_lists(depth, &v));
            assert_eq!(
                r.0, REFUSED,
                "function value: {what} at depth {depth} was accepted"
            );
        }
    }
    assert_eq!(h.release(f), OK);
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    for depth in [0usize, 1, 3] {
        for (what, v) in json_ok_values() {
            let r = one_host_call(&h, "cb_json", &[], 0, &in_lists(depth, &v));
            assert_eq!(
                r.0,
                RETURNED,
                "reply: {what} at depth {depth}: {}",
                text(&r)
            );
        }
        for (what, v) in json_bad_values(&h) {
            let r = one_host_call(&h, "cb_json", &[], 0, &in_lists(depth, &v));
            assert_eq!(
                r.0,
                PANICKED,
                "reply: {what} at depth {depth} was accepted: {}",
                text(&r)
            );
            let v = h.dyn_dec(&mut Rd::new(&r.1));
            assert_eq!(v["class"], "baml.panics.HostContractViolation", "{v}");
        }
    }
}

/// A function that surely reaches a `rust function` the native runtime does
/// not implement is not exported: `describe`'s `not_exported` names the
/// builtin. One that reaches an implemented rust function stays.
#[test]
fn functions_reaching_unimplemented_builtins_are_left_out() {
    let (_g, h) = host();
    assert!(
        !h.s.ids.contains_key("span_now"),
        "span_now must not be exported"
    );
    let left: Vec<&Json> = h.s.describe["not_exported"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["name"] == "span_now")
        .collect();
    assert_eq!(left.len(), 1, "{}", h.s.describe["not_exported"]);
    let why = left[0]["reason"].as_str().unwrap();
    assert!(why.contains("reflect.Class.builder"), "{why}");
    // `dur` calls `baml.time.Duration.from_milliseconds`, a rust function
    // the runtime has; `kind_of` calls `reflect.Type.of_value`, which the
    // runtime implements since `bex2-stdlib-complete`.
    assert!(h.s.ids.contains_key("dur"));
    assert!(h.s.ids.contains_key("kind_of"));
}

type InstFn =
    unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;

/// `baml_lib_instantiate`: `(rc, derived id, entry JSON or message)`.
fn instantiate(h: &H, name: &str, type_args: &str) -> (i32, u64, String) {
    // SAFETY: the signature of `baml_lib.h`.
    let f: InstFn = unsafe { *lib().get(b"baml_lib_instantiate").unwrap() };
    let mut id = 0u64;
    let mut out = vec![0u8; 8192];
    let mut n = 0usize;
    // SAFETY: valid buffers of the given lengths.
    let rc = unsafe {
        f(
            h.s.id(name),
            type_args.as_ptr(),
            type_args.len(),
            &raw mut id,
            out.as_mut_ptr(),
            out.len(),
            &raw mut n,
        )
    };
    out.truncate(n.min(out.len()));
    (rc, id, String::from_utf8_lossy(&out).into_owned())
}

/// `call_sync` of a derived id.
fn sync_id(h: &H, id: u64, args: &[u8]) -> (u32, Vec<u8>) {
    let mut out = vec![0u8; 1 << 16];
    let mut r = LibResult::default();
    // SAFETY: valid buffers of the given lengths.
    let rc = unsafe {
        (h.s.api.call_sync)(
            0,
            id,
            args.as_ptr(),
            args.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut r,
        )
    };
    assert_eq!(rc, OK, "call_sync of {id} returned {rc}");
    out.truncate(r.len as usize);
    (r.status, out)
}

/// A host's type argument naming a recursive alias (`{"kind": "alias"}`)
/// goes through the alias: the derived function checks its values against
/// json at every depth. The alias's describe form (unrolled once) is a
/// different instantiation, and an unknown alias is refused.
#[test]
fn type_arguments_naming_a_recursive_alias_are_checked_at_every_depth() {
    let (_g, h) = host();
    let (rc, id, entry) = instantiate(
        &h,
        "ident",
        r#"[{"kind": "alias", "qualified_name": "baml.json.json"}]"#,
    );
    assert_eq!(rc, OK, "{entry}");
    // The short name works when one alias has it, and gives the same id.
    let (rc, again, _) = instantiate(&h, "ident", r#"[{"kind": "alias", "name": "json"}]"#);
    assert_eq!((rc, again), (OK, id));
    // Its parameter reads like json's describe form.
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(
        entry["params"][0]["type"],
        h.func("echo_json")["params"][0]["type"]
    );
    for depth in [0usize, 1, 3] {
        for (what, v) in json_ok_values() {
            let r = sync_id(&h, id, &json_arg(&in_lists(depth, &v)));
            assert_eq!(r.0, RETURNED, "{what} at depth {depth}: {}", text(&r));
        }
        for (what, v) in json_bad_values(&h) {
            let r = sync_id(&h, id, &json_arg(&in_lists(depth, &v)));
            assert_eq!(r.0, REFUSED, "{what} at depth {depth} was accepted");
        }
    }
    let unrolled = serde_json::to_string(&json!([entry["params"][0]["type"]])).unwrap();
    let (rc, other, msg) = instantiate(&h, "ident", &unrolled);
    assert_eq!(rc, OK, "{msg}");
    assert_ne!(other, id, "the unrolled form is a different instantiation");
    let (rc, _, msg) = instantiate(&h, "ident", r#"[{"kind": "alias", "name": "nope"}]"#);
    assert_ne!(rc, OK);
    assert!(msg.contains("unknown recursive alias `nope`"), "{msg}");
}

/// Instantiated signatures: the scanner and the decoder substitute alike
/// (the README's flat rules: `T?` with T = `int?` is one presence byte, `T |
/// int` with T = `int` is `int`). Accepted calls run the debug cross check
/// with a host value token after the instantiated value; a call refused at
/// its first argument reports that token only if the scanner walked the
/// instantiated value as the decoder would have.
#[test]
fn scanner_agrees_with_the_decoder_on_instantiated_signatures() {
    let (_g, h) = host();
    let int = r#"{"kind": "int"}"#;
    let opt_int = r#"{"kind": "optional", "of": {"kind": "int"}}"#;
    let union = r#"{"kind": "union", "members": [{"kind": "int"}, {"kind": "string"}]}"#;
    let cases: Vec<(&str, String, Vec<u8>)> = vec![
        // T? with T = int?: present, then absent.
        (
            "g_opt",
            format!("[{opt_int}]"),
            W::new().u8(1).i64(7).bytes(),
        ),
        ("g_opt", format!("[{opt_int}]"), vec![0]),
        // T | int with T = int: a plain int.
        ("g_or_int", format!("[{int}]"), W::new().i64(9).bytes()),
        // T[] with T = int | string: members self-describing.
        (
            "g_list",
            format!("[{union}]"),
            W::new().u32(2).u8(2).i64(1).u8(4).str("s").bytes(),
        ),
        // Box<T> with T = int?: its field is one presence byte.
        (
            "g_box",
            format!("[{opt_int}]"),
            W::new().u8(1).i64(5).bytes(),
        ),
        ("g_box", format!("[{opt_int}]"), vec![0]),
        // OptBox<T> (field `T?`) with T = int?: still one presence byte.
        (
            "g_optbox",
            format!("[{opt_int}]"),
            W::new().u8(1).i64(6).bytes(),
        ),
        ("g_optbox", format!("[{opt_int}]"), vec![0]),
    ];
    for (i, (name, targs, x)) in cases.into_iter().enumerate() {
        let (rc, id, msg) = instantiate(&h, name, &targs);
        assert_eq!(rc, OK, "{name}{targs}: {msg}");
        let args = |token: u64, n_present: bool| {
            let mut w = if n_present {
                W::new().arg().i64(1)
            } else {
                W::new().omit()
            };
            w = w.arg().raw(&x).arg().u8(17).u64(token);
            w.bytes()
        };
        let r = sync_id(&h, id, &args(100 + i as u64, true));
        assert_eq!(r.0, RETURNED, "{name}{targs} case {i}: {}", text(&r));
        // Results write a union member in the member-index form.
        let want = if name == "g_list" {
            W::new().u32(2).u32(0).i64(1).u32(1).str("s").bytes()
        } else {
            x.clone()
        };
        assert_eq!(r.1, want, "{name}{targs} case {i}: the value comes back");
        // Refused at its first argument: the scanner finds the token after
        // the instantiated value.
        let token = 200 + i as u64;
        let r = sync_id(&h, id, &args(token, false));
        assert_eq!(r.0, REFUSED, "{name}{targs} case {i}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut seen = false;
        while !seen && std::time::Instant::now() < deadline {
            if let Some((ev, _)) = h.s.next_event(std::time::Duration::from_millis(200)) {
                seen = ev.kind == 5 && ev.host_fn == token;
            }
        }
        assert!(
            seen,
            "{name}{targs} case {i}: token {token} of a refused call not reported"
        );
    }
}

/// No optional of an optional or of null, and no optional, union or null as
/// a union member, anywhere in a described type (README, Unions and
/// optionals).
fn assert_flat(ty: &Json, at: &str) {
    match ty {
        Json::Object(m) => {
            match m.get("kind").and_then(Json::as_str) {
                Some("optional") => {
                    let of = ty["of"]["kind"].as_str().unwrap_or("");
                    assert!(
                        !matches!(of, "optional" | "null"),
                        "{at}: an optional of {of}: {ty}"
                    );
                }
                Some("union") => {
                    for mem in ty["members"].as_array().unwrap() {
                        let k = mem["kind"].as_str().unwrap_or("");
                        assert!(
                            !matches!(k, "optional" | "union" | "null"),
                            "{at}: a union with a member of kind {k}: {ty}"
                        );
                    }
                }
                _ => {}
            }
            for (k, v) in m {
                assert_flat(v, &format!("{at}.{k}"));
            }
        }
        Json::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                assert_flat(v, &format!("{at}[{i}]"));
            }
        }
        _ => {}
    }
}

/// The flat form of a union, on described types (what a host does after it
/// substitutes a generic class's fields).
fn host_flatten(members: Vec<Json>) -> Json {
    fn collect(t: Json, out: &mut Vec<Json>, nullable: &mut bool) {
        match t["kind"].as_str().unwrap() {
            "null" => *nullable = true,
            "optional" => {
                *nullable = true;
                collect(t["of"].clone(), out, nullable);
            }
            "union" => {
                for m in t["members"].as_array().unwrap() {
                    collect(m.clone(), out, nullable);
                }
            }
            _ => {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }
    let (mut out, mut nullable) = (Vec::new(), false);
    for m in members {
        collect(m, &mut out, &mut nullable);
    }
    let core = match out.len() {
        0 => return json!({"kind": "null"}),
        1 => out.pop().unwrap(),
        _ => json!({"kind": "union", "members": out}),
    };
    if nullable {
        json!({"kind": "optional", "of": core})
    } else {
        core
    }
}

/// A generic class's declared field type with its arguments substituted,
/// as a host computes it (README, Generic functions and methods).
fn host_substitute(ty: &Json, args: &[Json]) -> Json {
    let s = |t: &Json| host_substitute(t, args);
    match ty["kind"].as_str().unwrap() {
        "erased" if ty.get("type_param").is_some() => {
            args[ty["type_param"].as_u64().unwrap() as usize].clone()
        }
        "list" => json!({"kind": "list", "of": s(&ty["of"])}),
        "map" => json!({"kind": "map", "key": s(&ty["key"]), "value": s(&ty["value"])}),
        "optional" => host_flatten(vec![json!({"kind": "null"}), s(&ty["of"])]),
        "union" => host_flatten(ty["members"].as_array().unwrap().iter().map(s).collect()),
        _ => ty.clone(),
    }
}

/// The kind of a json-like test value as a member kind.
fn value_kind(v: &Json) -> &'static str {
    match v {
        Json::Null => "null",
        Json::Bool(_) => "bool",
        Json::Number(_) => "int",
        Json::String(_) => "string",
        Json::Array(_) => "list",
        Json::Object(_) => "map",
    }
}

/// Writes a json-like value self-describing.
fn enc_dyn(w: &mut Vec<u8>, v: &Json) {
    match v {
        Json::Null => w.push(0),
        Json::Bool(b) => w.extend([1, u8::from(*b)]),
        Json::Number(n) => {
            w.push(2);
            w.extend(n.as_i64().unwrap().to_le_bytes());
        }
        Json::String(s) => w.extend(W::new().u8(4).str(s).bytes()),
        Json::Array(a) => {
            w.extend(W::new().u8(7).u32(a.len() as u32).bytes());
            for x in a {
                enc_dyn(w, x);
            }
        }
        Json::Object(m) => {
            w.extend(W::new().u8(8).u32(m.len() as u32).bytes());
            for (k, x) in m {
                w.extend(W::new().u8(4).str(k).bytes());
                enc_dyn(w, x);
            }
        }
    }
}

/// Writes a json-like value in the typed form of described type `ty`, every
/// union value as tag 16 with the member index `describe` lists.
fn enc_typed(w: &mut Vec<u8>, ty: &Json, v: &Json) {
    match ty["kind"].as_str().unwrap() {
        "optional" if v.is_null() => w.push(0),
        "optional" => {
            w.push(1);
            enc_typed(w, &ty["of"], v);
        }
        "union" => {
            let ms = ty["members"].as_array().unwrap();
            let i = ms
                .iter()
                .position(|m| m["kind"] == value_kind(v))
                .unwrap_or_else(|| panic!("no member for {v} in {ty}"));
            w.push(16);
            w.extend((i as u32).to_le_bytes());
            enc_typed(w, &ms[i], v);
        }
        "unknown" => enc_dyn(w, v),
        "bool" => w.push(u8::from(v.as_bool().unwrap())),
        "int" => w.extend(v.as_i64().unwrap().to_le_bytes()),
        "string" => w.extend(W::new().str(v.as_str().unwrap()).bytes()),
        "list" => {
            let a = v.as_array().unwrap();
            w.extend((a.len() as u32).to_le_bytes());
            for x in a {
                enc_typed(w, &ty["of"], x);
            }
        }
        "map" => {
            let m = v.as_object().unwrap();
            w.extend((m.len() as u32).to_le_bytes());
            for (k, x) in m {
                enc_typed(w, &ty["key"], &json!(k));
                enc_typed(w, &ty["value"], x);
            }
        }
        other => panic!("cannot write {other} for {v}"),
    }
}

/// Reads a json-like value self-describing.
fn dec_dyn(r: &mut Rd<'_>) -> Json {
    match r.u8() {
        0 => Json::Null,
        1 => json!(r.u8() != 0),
        2 => json!(r.i64()),
        4 => json!(r.str()),
        7 => Json::Array((0..r.u32()).map(|_| dec_dyn(r)).collect()),
        8 => {
            let n = r.u32();
            let mut m = serde_json::Map::new();
            for _ in 0..n {
                assert_eq!(r.u8(), 4, "a string key");
                let k = r.str();
                m.insert(k, dec_dyn(r));
            }
            Json::Object(m)
        }
        t => panic!("unexpected tag {t}"),
    }
}

/// Reads a json-like value in the typed form of described type `ty`.
fn dec_typed(r: &mut Rd<'_>, ty: &Json) -> Json {
    match ty["kind"].as_str().unwrap() {
        "optional" => {
            if r.u8() == 0 {
                Json::Null
            } else {
                dec_typed(r, &ty["of"])
            }
        }
        "union" => {
            let i = r.u32() as usize;
            let m = &ty["members"][i];
            assert!(m.is_object(), "member {i} of {ty}");
            let v = dec_typed(r, m);
            assert_eq!(value_kind(&v), m["kind"], "member {i} of {ty}");
            v
        }
        "unknown" => dec_dyn(r),
        "bool" => json!(r.u8() != 0),
        "int" => json!(r.i64()),
        "string" => json!(r.str()),
        "list" => Json::Array((0..r.u32()).map(|_| dec_typed(r, &ty["of"])).collect()),
        "map" => {
            let n = r.u32();
            let mut m = serde_json::Map::new();
            for _ in 0..n {
                let Json::String(k) = dec_typed(r, &ty["key"]) else {
                    panic!("a string key")
                };
                m.insert(k, dec_typed(r, &ty["value"]));
            }
            Json::Object(m)
        }
        other => panic!("cannot read {other}"),
    }
}

/// Whether a kind-5 event carrying `token` arrives within ten seconds.
fn token_reported(h: &H, token: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some((ev, _)) = h.s.next_event(std::time::Duration::from_millis(200))
            && ev.kind == 5
            && ev.host_fn == token
        {
            return true;
        }
    }
    false
}

/// Sends `(n, x, h)` with `x` the `(type, value)` parts written one after
/// the other in their typed forms (a class instance's fields, or one value),
/// both directions: the call returns the same values read by the same types,
/// and the same call without `n` is refused with the scanner finding the
/// host value token after `x`.
fn round_trip(h: &H, what: &str, id: u64, parts: &[(Json, Json)], token: u64) {
    let mut x = Vec::new();
    for (ty, v) in parts {
        enc_typed(&mut x, ty, v);
    }
    let args = |token: u64, n_present: bool| {
        let w = if n_present {
            W::new().arg().i64(1)
        } else {
            W::new().omit()
        };
        w.arg().raw(&x).arg().u8(17).u64(token).bytes()
    };
    let r = sync_id(h, id, &args(token, true));
    assert_eq!(r.0, RETURNED, "{what} {parts:?}: {}", text(&r));
    let mut rd = Rd::new(&r.1);
    for (k, (ty, v)) in parts.iter().enumerate() {
        let got = dec_typed(&mut rd, ty);
        assert_eq!(&got, v, "{what}: part {k} comes back");
    }
    assert!(rd.done(), "{what}: trailing result bytes");
    let r = sync_id(h, id, &args(token + 1, false));
    assert_eq!(r.0, REFUSED, "{what} {parts:?}");
    assert!(
        token_reported(h, token + 1),
        "{what} {parts:?}: the scanner did not find the token after the value"
    );
}

/// A class instance's fields as `round_trip` parts.
fn class_parts(field_tys: &[(String, Json)], fields: &Json) -> Vec<(Json, Json)> {
    field_tys
        .iter()
        .map(|(name, ty)| (ty.clone(), fields[name].clone()))
        .collect()
}

/// The field types of class `name` as `describe` lists them, with `args`
/// substituted as a host does.
fn field_types(h: &H, name: &str, args: &[Json]) -> Vec<(String, Json)> {
    let def = h.type_def(u64::from(h.type_id(name)));
    def["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let ty = host_substitute(&f["type"], args);
            assert_flat(&ty, &format!("{name}.{}", f["name"]));
            (f["name"].as_str().unwrap().to_string(), ty)
        })
        .collect()
}

/// json, json? and T? with T a recursive alias, and lists and maps of them:
/// `describe` gives each flat (no optional of an optional), and the library
/// takes and gives the member indexes `describe` lists, the map included,
/// in a generic class (`JBox<T>` with T = json, `DeepTree`, `UJson`), in a
/// plain class's fields, and as parameters and results.
#[test]
fn recursive_aliases_in_optionals_and_generic_fields_are_flat() {
    let (_g, h) = host();
    assert_flat(&h.s.describe, "describe");
    let json_values = [
        json!({"k": [1, "two", {"n": null}], "e": []}),
        json!([true, 2, {}]),
        json!(7),
        json!("s"),
        json!(true),
        json!({}),
        Json::Null,
    ];
    let tree_values = [json!(5), json!([1, [2, []]]), json!([]), Json::Null];
    let ujson_values = [
        json!({"a": [1, {"b": null}]}),
        json!([false, "x"]),
        json!(3),
        Json::Null,
    ];
    // A plain json field reads the same as a json parameter.
    let jbox = h.type_def(u64::from(h.type_id("JBox")));
    assert_eq!(
        jbox["fields"][0]["type"],
        h.func("echo_json")["params"][0]["type"]
    );
    // `json?` is `json` (null is already a member).
    assert_eq!(jbox["fields"][1]["type"], jbox["fields"][0]["type"]);
    let mut token = 1000;
    for (alias, samples) in [
        ("baml.json.json", &json_values[..]),
        ("DeepTree", &tree_values[..]),
        ("UJson", &ujson_values[..]),
    ] {
        let (rc, id, entry) = instantiate(
            &h,
            "g_jbox",
            &format!(r#"[{{"kind": "alias", "name": "{alias}"}}]"#),
        );
        assert_eq!(rc, OK, "{alias}: {entry}");
        let entry: Json = serde_json::from_str(&entry).unwrap();
        assert_flat(&entry, &format!("g_jbox<{alias}>"));
        let args = entry["type_args"].as_array().unwrap().clone();
        let tys = field_types(&h, "JBox", &args);
        for (i, s) in samples.iter().enumerate() {
            // json fields take json values, T fields the alias's.
            let j = &json_values[i % json_values.len()];
            let fields = json!({
                "plain": j,
                "maybe": j,
                "value": s,
                "plains": [j, j],
                "maybes": {"k": j, "z": null},
                "values": [s, null],
                "by_key": {"k": s},
            });
            round_trip(
                &h,
                &format!("JBox<{alias}>"),
                id,
                &class_parts(&tys, &fields),
                token,
            );
            token += 2;
        }
    }
    let id = h.s.id("echo_alias_hold");
    let tys = field_types(&h, "AliasHold", &[]);
    // A plain class's `json?` is `json`; `DeepTree?` is an optional of
    // DeepTree's two members.
    assert_eq!(tys[0].1, h.func("echo_json")["params"][0]["type"]);
    assert_eq!(
        tys[3].1["of"]["members"].as_array().map(Vec::len),
        Some(2),
        "{}",
        tys[3].1
    );
    for (i, t) in tree_values.iter().enumerate() {
        let j = &json_values[i % json_values.len()];
        let u = &ujson_values[i % ujson_values.len()];
        let fields = json!({
            "maybe": j,
            "maybes": [j, null],
            "maybe_by_key": {"k": j, "z": null},
            "tree": t,
            "trees": [t, null],
            "ujson": u,
            "ujsons": {"k": u},
        });
        round_trip(&h, "AliasHold", id, &class_parts(&tys, &fields), token);
        token += 2;
    }
    // As a parameter and a result: `x?`, `x?[]` and `map<string, x?>`.
    for (base, samples) in [
        ("json", &json_values[..]),
        ("tree", &tree_values[..]),
        ("ujson", &ujson_values[..]),
    ] {
        for shape in ["", "_list", "_map"] {
            let name = format!("opt_{base}{shape}");
            let f = h.func(&name);
            let ty = f["params"][1]["type"].clone();
            assert_eq!(
                f["returns"], ty,
                "{name}: the result reads as the parameter"
            );
            assert_flat(&ty, &name);
            if base == "json" && shape.is_empty() {
                assert_eq!(ty, h.func("echo_json")["params"][0]["type"]);
            }
            for s in samples {
                let v = match shape {
                    "" => s.clone(),
                    "_list" => json!([s, null, s]),
                    _ => json!({"k": s, "z": null}),
                };
                round_trip(&h, &name, h.s.id(&name), &[(ty.clone(), v)], token);
                token += 2;
            }
        }
    }
}

/// A projection whose base is pinned by its bound (`T.Item` with `T extends
/// PSource<Item = string>`) is `string`: in the template's `describe`, in an
/// instance's, and on the wire (the typed form), as a result and as a
/// parameter. One whose base is not pinned is erased in the template and the
/// implementor's binding in an instance (`T = PText`).
#[test]
fn pinned_projections_are_their_reduced_type() {
    let (_g, h) = host();
    let string = json!({"kind": "string"});
    let take = h.func("take_psource");
    assert_eq!(take["returns"], string, "{take}");
    let give = h.func("give_pitem");
    assert_eq!(give["params"][1]["type"], string, "{give}");
    assert_eq!(give["returns"], string, "{give}");
    let targs = format!(r#"[{{"kind": "class", "id": {}}}]"#, h.type_id("PText"));
    let (rc, id, entry) = instantiate(&h, "take_psource", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["returns"], string, "{entry}");
    let r = sync_id(&h, id, &W::new().arg().str("hello").bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        W::new().str("hello").bytes(),
        "the typed form of a string"
    );
    let (rc, id, entry) = instantiate(&h, "give_pitem", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["params"][1]["type"], string, "{entry}");
    assert_eq!(entry["returns"], string, "{entry}");
    let r = sync_id(
        &h,
        id,
        &W::new().arg().str("unused").arg().str("item").bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, W::new().str("item").bytes());
    // Not pinned: erased in the template, the implementor's binding in an
    // instance whose base is known.
    let open = h.func("take_open");
    assert_eq!(open["returns"]["kind"], "erased", "{open}");
    let (rc, id, entry) = instantiate(&h, "take_open", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["returns"], string, "{entry}");
    let r = sync_id(&h, id, &W::new().arg().str("open").bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, W::new().str("open").bytes());
}

/// One union written in two orders has one numbering on the wire and in
/// `describe` (the canonical order), and each place still matches a value
/// that fits more than one member by its own written order.
#[test]
fn union_member_numbers_do_not_depend_on_the_order_written() {
    let (_g, h) = host();
    let bool_string = json!({"kind": "union", "members": [{"kind": "bool"}, {"kind": "string"}]});
    let int_float = json!({"kind": "union", "members": [{"kind": "int"}, {"kind": "float"}]});
    for f in ["order_sb", "order_bs"] {
        assert_eq!(h.func(f)["params"][0]["type"], bool_string, "{f}");
        assert_eq!(h.func(f)["returns"], bool_string, "{f}");
        // Member 0 is `bool`, member 1 `string`, in both.
        let r = h.sync(f, &W::new().arg().u8(16).u32(0).u8(1).bytes());
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        assert_eq!(r.1, W::new().u32(0).u8(1).bytes(), "{f}");
        let r = h.sync(f, &W::new().arg().u8(16).u32(1).str("s").bytes());
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        assert_eq!(r.1, W::new().u32(1).str("s").bytes(), "{f}");
        // Self-describing: the same members.
        let r = h.sync(f, &W::new().arg().u8(4).str("t").bytes());
        assert_eq!(r.1, W::new().u32(1).str("t").bytes(), "{f}");
    }
    for f in ["order_if", "order_fi"] {
        assert_eq!(h.func(f)["params"][0]["type"], int_float, "{f}");
        assert_eq!(h.func(f)["returns"], int_float, "{f}");
    }
    // The string "a" fits both `string` and the literal `"a"`, and a scalar
    // has no run-time member: the first member written that takes it is
    // chosen, the literal under `"a" | string` and `string` under `string
    // | "a"`, each with its canonical number (`string` 0, `"a"` 1; a
    // literal's typed form is empty).
    let string_a = json!({"kind": "union", "members": [
        {"kind": "string"}, {"kind": "literal", "value": "a"}]});
    assert_eq!(h.func("order_la")["returns"], string_a);
    assert_eq!(h.func("order_al")["returns"], string_a);
    let r = h.sync("order_la", &W::new().arg().str("a").bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, W::new().u32(1).bytes(), "the literal, written first");
    let r = h.sync("order_al", &W::new().arg().str("a").bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        W::new().u32(0).str("a").bytes(),
        "string, written first"
    );
}

/// The handle id and count of a live handle: `(handles, handle_counts)`.
fn handle_stats(h: &H) -> (u64, u64) {
    let st = h.stats();
    (
        st["handles"].as_u64().unwrap(),
        st["handle_counts"].as_u64().unwrap(),
    )
}

/// One BAML object is one handle id while the host holds it: every crossing
/// carries the same id and counts one more; each release gives one back; at
/// zero the id is forgotten and a later crossing gets a new one. Passing a
/// handle back does not change its count.
#[test]
fn one_object_crosses_as_one_handle() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 1));
    let arg = W::new().arg().u64(d).bytes();
    // The same object across several calls.
    for i in 0..3u64 {
        let v = h.returned("tok_echo", h.sync("tok_echo", &arg));
        assert_eq!(handle_of(&v), d);
        assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2 + i));
    }
    // Passing it back without it crossing again changes nothing.
    let _ = h.sync("tok_cancelled", &arg);
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 4));
    // Twice in one result: one id, two counts. In a field, a map value and
    // a union member.
    let v = h.returned("tok_twice", h.sync("tok_twice", &arg));
    assert_eq!(
        v.as_array()
            .unwrap()
            .iter()
            .map(handle_of)
            .collect::<Vec<_>>(),
        [d, d]
    );
    let v = h.returned("tok_pair", h.sync("tok_pair", &arg));
    assert_eq!((handle_of(&v["a"]), handle_of(&v["b"])), (d, d));
    let v = h.returned("tok_map", h.sync("tok_map", &arg));
    assert_eq!((handle_of(&v[0][1]), handle_of(&v[1][1])), (d, d));
    let v = h.returned("tok_or_int", h.sync("tok_or_int", &arg));
    assert_eq!(handle_of(&v["value"]), d, "{v}");
    let counts = base.1 + 4 + 2 + 2 + 2 + 1;
    assert_eq!(handle_stats(&h), (base.0 + 1, counts));
    // Release in any order: the id lives until the last count goes.
    for left in (1..counts - base.1).rev() {
        assert_eq!(h.release(d), OK);
        assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + left));
        assert_eq!(h.sync("tok_cancelled", &arg).0, RETURNED);
    }
    assert_eq!(h.release(d), OK);
    assert_eq!(handle_stats(&h), base);
    assert_eq!(h.release(d), UNKNOWN_HANDLE);
    assert_eq!(h.sync("tok_cancelled", &arg).0, REFUSED);
    // After the last release a new crossing of a new object gets a new id.
    let e = handle_of(&h.returned("tok", h.sync("tok", &[])));
    assert_ne!(e, d);
    assert_eq!(h.release(e), OK);
    // A function value returned twice in one result: one id, two counts.
    let v = h.returned("fn_twice", h.sync("fn_twice", &[]));
    let fs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(fs[0], fs[1], "{v}");
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2));
    assert_eq!(h.release(fs[0]), OK);
    assert_eq!(h.release(fs[1]), OK);
    assert_eq!(handle_stats(&h), base);
}

/// The same object survives collections between its crossings: the id is
/// found again after the collector moved the object (more collections in
/// gc mode).
#[test]
fn one_handle_survives_collections_between_crossings() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
    let arg = W::new().arg().u64(d).bytes();
    for i in 0..20 {
        let _ = h.sync("chain", &W::new().arg().i64(50 + i).bytes());
        let v = h.returned("tok_echo", h.sync("tok_echo", &arg));
        assert_eq!(handle_of(&v), d, "after churn {i}");
    }
    for _ in 0..21 {
        assert_eq!(h.release(d), OK);
    }
    assert_eq!(handle_stats(&h), base);
}

/// A crossing that races a release from another thread never frees an id
/// the host is about to receive: whichever comes first, every id the host
/// gets resolves, and the counts end at zero.
#[test]
fn a_crossing_racing_a_release_keeps_its_id() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    for round in 0..50 {
        let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
        let arg = W::new().arg().u64(d).bytes();
        let (got, released) = std::thread::scope(|sc| {
            let t = sc.spawn(|| h.release(d));
            let r = h.sync("tok_echo", &arg);
            (r, t.join().unwrap())
        });
        assert_eq!(released, OK);
        if got.0 == RETURNED {
            // The echo read the handle before the release: the object
            // crossed back, under the same id while the host still held it,
            // or under a new one after the release freed it.
            let back = handle_of(&h.returned("tok_echo", got));
            assert_eq!(
                h.sync("tok_cancelled", &W::new().arg().u64(back).bytes()).0,
                RETURNED
            );
            assert_eq!(h.release(back), OK);
        } else {
            assert_eq!(got.0, REFUSED, "{}", text(&got));
        }
        assert_eq!(handle_stats(&h), base, "round {round}");
    }
}

/// A host call's argument and a callback's return: the argument counts one
/// more, the handle the callback passes back changes nothing, and the result
/// counts one more, all under one id.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn one_handle_through_a_host_call() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &[])));
    let mut args = W::new().arg().u8(1).u64(79).bytes();
    args.extend(W::new().arg().u64(d).bytes());
    let id = h.s.start_call("cb_tok", &args);
    let next = || loop {
        let (ev, bytes) =
            h.s.next_event(std::time::Duration::from_secs(10))
                .expect("an event");
        if ev.kind != 3 && ev.kind != 5 {
            return (ev, bytes);
        }
    };
    let (ev, bytes) = next();
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 79));
    assert!(
        bytes.windows(8).any(|w| w == d.to_le_bytes()),
        "the host call's argument carries the same id"
    );
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2));
    // A callback's result is self-describing: tag 12, the handle, its kind
    // (2: an object).
    let reply = W::new().u8(12).u64(d).u8(2).bytes();
    let rc = unsafe { (h.s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) };
    assert_eq!(rc, OK);
    let (ev, bytes) = next();
    assert_eq!(
        (ev.kind, ev.call, ev.status),
        (EVENT_FINISHED, id, RETURNED),
        "{}",
        h.dyn_dec(&mut Rd::new(&bytes))
    );
    assert_eq!(bytes, W::new().u64(d).bytes(), "the result is the same id");
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 3));
    for _ in 0..3 {
        assert_eq!(h.release(d), OK);
    }
    assert_eq!(handle_stats(&h), base);
}

/// A field whose name starts with `_` means nothing to the bridge: such a
/// class is listed with all its fields in declaration order and crosses by
/// them, built by the host and returned like any class. Only a `rust class`
/// crosses as a handle; `baml.time.Duration` (a `_nanoseconds` field)
/// crosses by its fields.
#[test]
fn a_class_with_an_underscore_field_crosses_by_its_fields() {
    let (_g, h) = host();
    let def = h.type_def(u64::from(h.type_id("Secret")));
    assert_eq!(def["kind"], "class", "{def}");
    let names: Vec<&str> = def["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["name", "_token"]);
    let v = h.returned(
        "echo_secret",
        h.sync("echo_secret", &W::new().arg().str("ada").str("t0k").bytes()),
    );
    assert_eq!(v, json!({"name": "ada", "_token": "t0k"}));
    let d = h.returned("dur", h.sync("dur", &W::new().arg().i64(1500).bytes()));
    assert_eq!(
        d,
        json!({"_nanoseconds": {"neg": false, "mag": mag(1_500_000_000)}})
    );
    let ns = h.returned(
        "dur_ns",
        h.sync(
            "dur_ns",
            &W::new().arg().u8(0).blob(&mag(1_500_000_000)).bytes(),
        ),
    );
    assert_eq!(ns, json!({"neg": false, "mag": mag(1_500_000_000)}));
    let token = h.type_def(u64::from(h.type_id("baml.spawn.CancelToken")));
    assert_eq!(token["kind"], "opaque", "{token}");
}
