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

fn session() -> (std::sync::MutexGuard<'static, ()>, Session) {
    use_fixture("codec.baml");
    let g = serial();
    (g, Session::start())
}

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

fn slot_unlisted_enum(enum_name: &str, variant_name: &str) -> Vec<u8> {
    let mut out = vec![SLOT_UNLISTED_ENUM];
    out.extend(strb(enum_name));
    out.extend(strb(variant_name));
    out
}

fn panic_record(class_name: &str, fields: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![SLOT_PANIC_RECORD];
    out.extend(strb(class_name));
    out.extend((fields.len() as u32).to_le_bytes());
    for (k, v) in fields {
        out.extend(strb(k));
        out.extend_from_slice(v);
    }
    out
}

struct H {
    s: Session,
}

impl H {
    fn next_event(&self) -> (LibEvent, Vec<u8>) {
        loop {
            let (ev, bytes) = self
                .s
                .next_event(std::time::Duration::from_secs(10))
                .expect("an event");
            if ev.kind != EVENT_HOST_FN_DROPPED && ev.kind != EVENT_HOST_VALUE_DROPPED {
                return (ev, bytes);
            }
        }
    }

    fn sync(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        let (rc, r, b) = self.s.sync(name, args);
        if rc == TOO_SMALL {
            let data = self.s.take_staged(r.call, r.len as usize);
            return (r.status, data);
        }
        assert_eq!(rc, OK, "{name}: call_sync returned {rc}");
        (r.status, b)
    }

    fn run(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        self.s.call_async(name, args)
    }

    /// The result of `name`, which is the same from a sync and an async call.
    fn both(&self, name: &str, args: &[u8]) -> Json {
        let v = self.returned(name, self.sync(name, args));
        assert_eq!(self.returned(name, self.run(name, args)), v, "{name}");
        v
    }

    fn func(&self, name: &str) -> &Json {
        &self.s.describe["functions"][self.s.id(name) as usize]
    }

    fn type_def(&self, id: u64) -> &Json {
        &self.s.describe["types"][id as usize]
    }

    fn type_id(&self, name: &str) -> u32 {
        self.s.type_id(name)
    }

    fn release(&self, handle: u64) -> i32 {
        self.s.release(handle)
    }

    fn alloc(&self, type_id: u32, payload: &[u8]) -> u64 {
        self.s.alloc(type_id, payload)
    }

    fn alloc_typed(&self, type_json: &str, payload: &[u8]) -> u64 {
        self.s.alloc_typed(type_json, payload)
    }

    fn try_alloc(&self, type_id: u32, payload: &[u8]) -> i32 {
        let f: libloading::Symbol<
            '_,
            unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_alloc").unwrap() };
        let mut h = 0u64;
        unsafe { f(type_id, payload.as_ptr(), payload.len(), &raw mut h) }
    }

    fn try_alloc_typed(&self, type_json: &str, payload: &[u8]) -> i32 {
        let f: libloading::Symbol<
            '_,
            unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_alloc_typed").unwrap() };
        let mut h = 0u64;
        unsafe {
            f(
                type_json.as_ptr(),
                type_json.len(),
                payload.as_ptr(),
                payload.len(),
                &raw mut h,
            )
        }
    }

    fn last_error(&self) -> Json {
        let f: libloading::Symbol<'_, unsafe extern "C" fn(*mut u8, usize) -> usize> =
            unsafe { lib().get(b"baml_lib_last_error").unwrap() };
        let n = unsafe { f(std::ptr::null_mut(), 0) };
        if n == 0 {
            return Json::Null;
        }
        let mut buf = vec![0u8; n];
        unsafe { f(buf.as_mut_ptr(), buf.len()) };
        serde_json::from_slice(&buf).unwrap()
    }

    fn repr(&self, handle: u64) -> String {
        let f: libloading::Symbol<
            '_,
            unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_repr").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return String::from_utf8(self.s.take_staged(take_id, len)).unwrap();
        }
        assert_eq!(rc, OK, "repr failed rc={rc}");
        buf.truncate(len);
        String::from_utf8(buf).unwrap()
    }

    fn handle_type_id(&self, handle: u64) -> u32 {
        let f: libloading::Symbol<'_, unsafe extern "C" fn(u64, *mut u32) -> i32> =
            unsafe { lib().get(b"baml_lib_handle_type_id").unwrap() };
        let mut tid = u32::MAX;
        let rc = unsafe { f(handle, &raw mut tid) };
        assert_eq!(rc, OK, "baml_lib_handle_type_id failed rc={rc}");
        tid
    }

    fn nominal_type_id(&self, handle: u64, rtid: u32) -> u32 {
        let n = self.s.describe["types"].as_array().unwrap().len() as u32;
        if rtid < n {
            rtid
        } else {
            self.handle_type_id(handle)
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

    /// Decodes a single flat Format v7 slot from `r`.
    /// When `expand_composites` is true, `INSTANCE` / `LIST` / `MAP` / `TUPLE` handles
    /// are recursively inspected via handle ops and released; `OBJECT` / `FUNCTION` / `FUTURE`
    /// handles are returned as `{"handle": h, ...}` without being released.
    #[allow(clippy::many_single_char_names)]
    fn dec_slot(&self, r: &mut Rd<'_>, expand_composites: bool) -> Json {
        match r.u8() {
            SLOT_NULL => Json::Null,
            SLOT_BOOL => json!(r.u8() != 0),
            SLOT_INT => json!(r.i64()),
            SLOT_FLOAT => json!(r.f64()),
            SLOT_STRING => json!(r.str()),
            SLOT_BYTES => json!({ "bytes": r.blob() }),
            SLOT_BIGINT => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            SLOT_ENUM => {
                let def = self.type_def(u64::from(r.u32())).clone();
                let variant = def["variants"][r.u32() as usize].clone();
                json!({ "enum": def["qualified_name"], "variant": variant })
            }
            SLOT_UNLISTED_ENUM => json!({ "enum": r.str(), "variant": r.str() }),
            SLOT_REF_HANDLE => {
                let h = r.u64();
                let kind = r.u8();
                let rtid = r.u32();
                let tid = self.nominal_type_id(h, rtid);
                if !expand_composites {
                    let mut obj = serde_json::Map::new();
                    obj.insert("handle".to_string(), json!(h));
                    obj.insert("kind".to_string(), json!(kind));
                    if tid != u32::MAX {
                        obj.insert(
                            "class".to_string(),
                            self.type_def(u64::from(tid))["qualified_name"].clone(),
                        );
                    }
                    return Json::Object(obj);
                }
                match kind {
                    KIND_INSTANCE => {
                        let def = self.type_def(u64::from(tid)).clone();
                        let mut fields = serde_json::Map::new();
                        for (i, f) in def["fields"].as_array().unwrap().iter().enumerate() {
                            let fb = self.s.field_get(h, tid, i as u32);
                            let mut fr = Rd::new(&fb);
                            let fv = self.dec_slot(&mut fr, true);
                            assert!(fr.done());
                            fields.insert(f["name"].as_str().unwrap().to_string(), fv);
                        }
                        assert_eq!(self.release(h), OK);
                        json!({ "class": def["qualified_name"], "fields": fields })
                    }
                    KIND_LIST => {
                        let n = self.s.list_len(h);
                        let mut items = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            let ib = self.s.list_get(h, i);
                            let mut ir = Rd::new(&ib);
                            let iv = self.dec_slot(&mut ir, true);
                            assert!(ir.done());
                            items.push(iv);
                        }
                        assert_eq!(self.release(h), OK);
                        Json::Array(items)
                    }
                    KIND_MAP => {
                        let eb = self.s.map_entries(h);
                        let mut er = Rd::new(&eb);
                        let n = er.u32();
                        let mut entries = Vec::with_capacity(n as usize);
                        for _ in 0..n {
                            let k = self.dec_slot(&mut er, true);
                            let v = self.dec_slot(&mut er, true);
                            entries.push(json!([k, v]));
                        }
                        assert!(er.done());
                        assert_eq!(self.release(h), OK);
                        json!({ "map": entries })
                    }
                    KIND_TUPLE => {
                        let n = self.s.tuple_len(h);
                        let mut items = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            let ib = self.s.tuple_get(h, i);
                            let mut ir = Rd::new(&ib);
                            let iv = self.dec_slot(&mut ir, true);
                            assert!(ir.done());
                            items.push(iv);
                        }
                        assert_eq!(self.release(h), OK);
                        json!({ "tuple": items })
                    }
                    _ => {
                        let mut obj = serde_json::Map::new();
                        obj.insert("handle".to_string(), json!(h));
                        obj.insert("kind".to_string(), json!(kind));
                        if tid != u32::MAX {
                            obj.insert(
                                "class".to_string(),
                                self.type_def(u64::from(tid))["qualified_name"].clone(),
                            );
                        }
                        Json::Object(obj)
                    }
                }
            }
            SLOT_HOST_VALUE => json!({ "host_value": r.u64() }),
            SLOT_TYPE => json!({ "type": r.str() }),
            SLOT_PANIC_RECORD => {
                let class = r.str();
                let n = r.u32();
                let mut fields = serde_json::Map::new();
                for _ in 0..n {
                    let k = r.str();
                    let v = self.dec_slot(r, false);
                    fields.insert(k, v);
                }
                json!({ "class": class, "fields": fields })
            }
            other => panic!("unexpected slot tag {other}"),
        }
    }

    fn returned(&self, name: &str, (status, bytes): (u32, Vec<u8>)) -> Json {
        assert_eq!(
            status,
            RETURNED,
            "{name}: status {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let mut r = Rd::new(&bytes);
        let v = self.dec_slot(&mut r, true);
        assert!(r.done(), "{name}: trailing result bytes");
        v
    }

    fn alloc_address(&self, street: &str, zip: i64) -> u64 {
        let aid = self.type_id("Address");
        self.alloc(aid, &args_of(&[slot_str(street), slot_int(zip)]))
    }

    fn alloc_person(
        &self,
        name: &str,
        age: i64,
        tags: &[&str],
        street: &str,
        zip: i64,
        nick: Option<&str>,
    ) -> u64 {
        let tag_slots: Vec<Vec<u8>> = tags.iter().map(|t| slot_str(t)).collect();
        let tags_h = self.alloc_typed(
            r#"{"kind":"list","of":{"kind":"string"}}"#,
            &args_of(&tag_slots),
        );
        let addr_h = self.alloc_address(street, zip);
        let nick_slot = match nick {
            Some(n) => slot_str(n),
            None => slot_null(),
        };
        let pid = self.type_id("Person");
        let p_h = self.alloc(
            pid,
            &args_of(&[
                slot_str(name),
                slot_int(age),
                slot_handle(tags_h),
                slot_handle(addr_h),
                nick_slot,
            ]),
        );
        assert_eq!(self.release(tags_h), OK);
        assert_eq!(self.release(addr_h), OK);
        p_h
    }

    /// Allocates a JSON value according to `baml.json.json` (or `UJson` / `DeepTree`),
    /// returning `(slot_bytes, allocated_handles_to_release)`.
    fn enc_json_slot(&self, alias: &str, v: &Json) -> (Vec<u8>, Vec<u64>) {
        match v {
            Json::Null => (slot_null(), vec![]),
            Json::Bool(b) => (slot_bool(*b), vec![]),
            Json::Number(n) => {
                if let Some(i) = n.as_i64() {
                    (slot_int(i), vec![])
                } else {
                    (slot_float(n.as_f64().unwrap()), vec![])
                }
            }
            Json::String(s) => (slot_str(s), vec![]),
            Json::Array(items) => {
                let mut child_slots = Vec::with_capacity(items.len());
                let mut child_handles = Vec::new();
                for item in items {
                    let (slot, hs) = self.enc_json_slot(alias, item);
                    child_slots.push(slot);
                    child_handles.extend(hs);
                }
                let ty_json = json!({
                    "kind": "list",
                    "of": { "kind": "alias", "qualified_name": alias }
                })
                .to_string();
                let h = self.alloc_typed(&ty_json, &args_of(&child_slots));
                for ch in child_handles {
                    assert_eq!(self.release(ch), OK);
                }
                (slot_handle(h), vec![h])
            }
            Json::Object(map) => {
                let mut payload = (map.len() as u32).to_le_bytes().to_vec();
                let mut child_handles = Vec::new();
                for (k, val) in map {
                    payload.extend(slot_str(k));
                    let (slot, hs) = self.enc_json_slot(alias, val);
                    payload.extend(slot);
                    child_handles.extend(hs);
                }
                let ty_json = json!({
                    "kind": "map",
                    "key": { "kind": "string" },
                    "value": { "kind": "alias", "qualified_name": alias }
                })
                .to_string();
                let h = self.alloc_typed(&ty_json, &payload);
                for ch in child_handles {
                    assert_eq!(self.release(ch), OK);
                }
                (slot_handle(h), vec![h])
            }
        }
    }

    /// Converts our expanded JSON representation (where maps are `{"map": [[k,v], ...]}`)
    /// back into plain serde JSON objects for deep JSON equality checks.
    fn unbox_map_json(v: &Json) -> Json {
        match v {
            Json::Object(m) if m.len() == 1 && m.contains_key("map") => {
                let mut obj = serde_json::Map::new();
                for pair in m["map"].as_array().unwrap() {
                    let k = pair[0].as_str().unwrap().to_string();
                    obj.insert(k, Self::unbox_map_json(&pair[1]));
                }
                Json::Object(obj)
            }
            Json::Array(a) => Json::Array(a.iter().map(Self::unbox_map_json).collect()),
            other => other.clone(),
        }
    }
}

fn host() -> (std::sync::MutexGuard<'static, ()>, H) {
    let (g, s) = session();
    (g, H { s })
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
        "class": "Person",
        "fields": {
            "name": name,
            "age": age,
            "tags": tags,
            "address": { "class": "Address", "fields": { "street": street, "zip": zip } },
            "nick": nick,
        }
    })
}

fn handle_of(v: &Json) -> u64 {
    v["handle"]
        .as_u64()
        .unwrap_or_else(|| panic!("no handle in {v}"))
}

fn mag(n: u64) -> Vec<u8> {
    let mut m = n.to_le_bytes().to_vec();
    while m.last() == Some(&0) {
        m.pop();
    }
    m
}

fn handle_stats(h: &H) -> (u64, u64) {
    let st = h.stats();
    (
        st["handles"].as_u64().unwrap(),
        st["handle_counts"].as_u64().unwrap(),
    )
}

#[test]
fn describe_lists_functions_and_types() {
    let (_g, h) = host();
    assert_eq!(h.s.describe["format"], 7);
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
        let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(x)])));
        assert_eq!(v, json!(x));
    }
    for x in [0.0, -0.0, 1.5, f64::INFINITY, f64::MIN_POSITIVE, -1e300] {
        let (st, bytes) = h.sync("echo_float", &args_of(&[slot_float(x)]));
        assert_eq!(st, RETURNED);
        assert_eq!(bytes, slot_float(x), "float {x}");
    }
    let nan = f64::from_bits(0x7ff8_0000_0000_1234);
    let (st, bytes) = h.sync("echo_float", &args_of(&[slot_float(nan)]));
    assert_eq!(st, RETURNED);
    assert_eq!(bytes[0], SLOT_FLOAT);
    assert!(f64::from_bits(u64::from_le_bytes(bytes[1..9].try_into().unwrap())).is_nan());
    for b in [true, false] {
        let v = h.returned("echo_bool", h.sync("echo_bool", &args_of(&[slot_bool(b)])));
        assert_eq!(v, json!(b));
    }
    let long = "λx.".repeat(3000);
    for s in ["", "Ada", "héllo wörld 🚀", long.as_str()] {
        let v = h.returned(
            "echo_string",
            h.sync("echo_string", &args_of(&[slot_str(s)])),
        );
        assert_eq!(v, json!(s));
    }
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    for b in [&[][..], &[0, 1, 255][..], &big[..]] {
        let v = h.returned(
            "echo_bytes",
            h.sync("echo_bytes", &args_of(&[slot_bytes(b)])),
        );
        assert_eq!(v, json!({ "bytes": b }));
    }
    let null = h.returned("echo_null", h.sync("echo_null", &args_of(&[slot_null()])));
    assert_eq!(null, Json::Null);
    let v = h.returned(
        "echo_string",
        h.run("echo_string", &args_of(&[slot_str("as")])),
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
            h.sync("echo_bigint", &args_of(&[slot_bigint(neg, &mag)])),
        );
        assert_eq!(v, json!({ "neg": neg, "mag": mag }));
    }
    let v = h.returned(
        "echo_bigint",
        h.sync("echo_bigint", &args_of(&[slot_bigint(true, &[0, 0, 0])])),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [] }));
    let v = h.returned(
        "echo_bigint",
        h.sync(
            "echo_bigint",
            &args_of(&[slot_bigint(false, &[7, 0, 0, 0, 0, 0, 0, 0, 0, 0])]),
        ),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [7] }));
    let v = h.returned(
        "bigint_double",
        h.sync(
            "bigint_double",
            &args_of(&[slot_bigint(false, &[0, 0, 0, 0, 0, 0, 0, 0, 1])]),
        ),
    );
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 0, 2] })
    );
    let v = h.returned(
        "bigint_double",
        h.sync("bigint_double", &args_of(&[slot_bigint(true, &[3])])),
    );
    assert_eq!(v, json!({ "neg": true, "mag": [6] }));
}

#[test]
fn classes_enums_and_containers() {
    let (_g, h) = host();
    let base = handle_stats(&h);

    let p_h = h.alloc_person(
        "Ada",
        36,
        &["math", "engines"],
        "Main St",
        12345,
        Some("Countess"),
    );
    let v = h.both("echo_person", &args_of(&[slot_handle(p_h)]));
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
    let (st, bytes) = h.run("echo_person", &args_of(&[slot_handle(p_h)]));
    assert_eq!((st, read_ref_handle(&bytes).0), (RETURNED, p_h));
    assert_eq!(h.release(p_h), OK);
    assert_eq!(h.release(p_h), OK);

    let p_h = h.alloc_person("Lin", 7, &[], "", 0, None);
    let v = h.both("birthday", &args_of(&[slot_handle(p_h)]));
    assert_eq!(v, person_json("Lin", 8, &[], "", 0, None));
    assert_eq!(h.release(p_h), OK);

    let pid = h.type_id("Person");
    let mut ps = Vec::new();
    for i in 0..3 {
        ps.push(h.alloc_person(&format!("p{i}"), i, &["t"], "s", i, None));
    }
    let p_slots: Vec<Vec<u8>> = ps.iter().map(|&ph| slot_handle(ph)).collect();
    let list_h = h.alloc_typed(
        &json!({"kind":"list","of":{"kind":"class","id":pid,"name":"Person"}}).to_string(),
        &args_of(&p_slots),
    );
    for ph in ps {
        assert_eq!(h.release(ph), OK);
    }
    let v = h.both("echo_people", &args_of(&[slot_handle(list_h)]));
    assert_eq!(v.as_array().unwrap().len(), 3);
    assert_eq!(v[2]["fields"]["name"], "p2");
    assert_eq!(h.release(list_h), OK);

    let cid = h.type_id("Color");
    let v = h.both("echo_color", &args_of(&[slot_enum(cid, 1)]));
    assert_eq!(v, json!({ "enum": "Color", "variant": "Green" }));
    let v = h.both("next_color", &args_of(&[slot_enum(cid, 2)]));
    assert_eq!(v, json!({ "enum": "Color", "variant": "Red" }));

    let v = h.both("echo_opt", &args_of(&[slot_int(9)]));
    assert_eq!(v, json!(9));
    let v = h.both("echo_opt", &args_of(&[slot_null()]));
    assert_eq!(v, Json::Null);

    let int_list_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2), slot_int(3), slot_int(-4)]),
    );
    let v = h.both("echo_list", &args_of(&[slot_handle(int_list_h)]));
    assert_eq!(v, json!([1, 2, 3, -4]));
    assert_eq!(h.release(int_list_h), OK);

    let empty_list_h = h.alloc_typed(r#"{"kind":"list","of":{"kind":"int"}}"#, &no_args());
    let v = h.both("echo_list", &args_of(&[slot_handle(empty_list_h)]));
    assert_eq!(v, json!([]));
    assert_eq!(h.release(empty_list_h), OK);

    let mut mp = 3u32.to_le_bytes().to_vec();
    mp.extend(slot_str("z"));
    mp.extend(slot_int(1));
    mp.extend(slot_str("a"));
    mp.extend(slot_int(2));
    mp.extend(slot_str("z"));
    mp.extend(slot_int(3));
    let map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &mp,
    );
    let v = h.both("echo_map", &args_of(&[slot_handle(map_h)]));
    assert_eq!(v, json!({ "map": [["z", 3], ["a", 2]] }));
    assert_eq!(h.release(map_h), OK);

    let mut cmp = 2u32.to_le_bytes().to_vec();
    cmp.extend(slot_enum(cid, 2));
    cmp.extend(slot_int(20));
    cmp.extend(slot_enum(cid, 0));
    cmp.extend(slot_int(1));
    let cmap_h = h.alloc_typed(
        &json!({"kind":"map","key":{"kind":"enum","id":cid,"name":"Color"},"value":{"kind":"int"}})
            .to_string(),
        &cmp,
    );
    let v = h.both("echo_color_map", &args_of(&[slot_handle(cmap_h)]));
    assert_eq!(
        v,
        json!({ "map": [
            [{"enum": "Color", "variant": "Blue"}, 20],
            [{"enum": "Color", "variant": "Red"}, 1]
        ] })
    );
    assert_eq!(h.release(cmap_h), OK);

    let tup_h = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"},{"kind":"string"}]}"#,
        &args_of(&[slot_int(5), slot_str("five")]),
    );
    let v = h.both("echo_tuple", &args_of(&[slot_handle(tup_h)]));
    assert_eq!(v, json!({ "tuple": [5, "five"] }));
    assert_eq!(h.release(tup_h), OK);

    assert_eq!(handle_stats(&h), base);
}

#[test]
fn host_tuples_carry_their_types() {
    let (_g, h) = host();
    let tup1 = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]},{"kind":"bool"}]}"#,
        &args_of(&[slot_int(1), slot_bool(true)]),
    );
    let v = h.returned(
        "tuple_has_declared_type",
        h.sync("tuple_has_declared_type", &args_of(&[slot_handle(tup1)])),
    );
    assert_eq!(v, json!(true));
    assert_eq!(h.release(tup1), OK);

    let tup2 = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"},{"kind":"string"}]}"#,
        &args_of(&[slot_int(7), slot_str("x")]),
    );
    let v = h.returned(
        "unknown_tuple_has_item_types",
        h.sync(
            "unknown_tuple_has_item_types",
            &args_of(&[slot_handle(tup2)]),
        ),
    );
    assert_eq!(v, json!(true));
    assert_eq!(h.release(tup2), OK);
}

#[test]
fn unions_and_unknown_values() {
    let (_g, h) = host();
    let v = h.both("echo_union", &args_of(&[slot_int(7)]));
    assert_eq!(v, json!(7));
    let v = h.both("echo_union", &args_of(&[slot_str("s")]));
    assert_eq!(v, json!("s"));
    let p_h = h.alloc_person("Ada", 1, &[], "x", 2, None);
    let v = h.both("echo_union", &args_of(&[slot_handle(p_h)]));
    assert_eq!(v, person_json("Ada", 1, &[], "x", 2, None));
    assert_eq!(h.release(p_h), OK);
    let r = h.sync("echo_union", &args_of(&[slot_float(1.0)]));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("expected"), "{}", text(&r));

    let v = h.both("pick", &args_of(&[slot_bool(true)]));
    assert_eq!(v, json!(1));
    let v = h.both("pick", &args_of(&[slot_bool(false)]));
    assert_eq!(v, json!("one"));

    let cid = h.type_id("Color");
    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_bool(true));
    let map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}"#,
        &mp,
    );
    let tup_h = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"unknown"},{"kind":"float"}]}"#,
        &args_of(&[slot_null(), slot_float(0.5)]),
    );
    let addr_h = h.alloc_address("Elm", 3);
    let list_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"unknown"}}"#,
        &args_of(&[
            slot_handle(map_h),
            slot_bigint(true, &[9]),
            slot_bytes(&[1, 2]),
            slot_handle(tup_h),
            slot_enum(cid, 2),
            slot_handle(addr_h),
        ]),
    );
    assert_eq!(h.release(map_h), OK);
    assert_eq!(h.release(tup_h), OK);
    assert_eq!(h.release(addr_h), OK);

    let v = h.both("echo_unknown", &args_of(&[slot_handle(list_h)]));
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
    assert_eq!(h.release(list_h), OK);

    let v = h.both("make_unknown", &no_args());
    assert_eq!(
        v,
        json!([
            1, 2.5, true, null, "x",
            { "map": [["n", 1], ["s", "two"], ["c", { "enum": "Color", "variant": "Blue" }]] },
            { "class": "Address", "fields": { "street": "Main", "zip": 7 } }
        ])
    );
}

#[test]
fn defaults_and_refused_arguments() {
    let (_g, h) = host();
    let v = h.returned(
        "with_default",
        h.sync("with_default", &args_of(&[slot_int(1), slot_omitted()])),
    );
    assert_eq!(v, json!(11));
    let v = h.returned(
        "with_default",
        h.sync("with_default", &args_of(&[slot_int(1), slot_int(5)])),
    );
    assert_eq!(v, json!(6));

    let cid = h.type_id("Color");
    let mut bad_utf8 = vec![SLOT_STRING];
    bad_utf8.extend(2u32.to_le_bytes());
    bad_utf8.extend([0xff, 0xfe]);
    let mut trailing = args_of(&[slot_int(1)]);
    trailing.push(0);
    let mut trunc_int = 1u32.to_le_bytes().to_vec();
    trunc_int.extend([SLOT_INT, 1, 2]);
    let mut null_trailing = args_of(&[slot_null()]);
    null_trailing.push(0);

    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("with_default", no_args(), "takes 2 arguments, got 0"),
        (
            "with_default",
            args_of(&[slot_omitted(), slot_omitted()]),
            "missing required argument `a`",
        ),
        ("echo_int", trailing, "trailing bytes"),
        ("echo_bool", args_of(&[vec![SLOT_BOOL, 2]]), "invalid bool"),
        ("echo_string", args_of(&[bad_utf8]), "UTF-8"),
        ("echo_color", args_of(&[slot_enum(cid, 3)]), "got index 3"),
        (
            "echo_list",
            u32::MAX.to_le_bytes().to_vec(),
            "exceeds remaining",
        ),
        (
            "echo_unknown",
            args_of(&[vec![99]]),
            "unexpected wire slot tag 99",
        ),
        (
            "echo_unknown",
            args_of(&[slot_handle(999)]),
            "is unknown or was released",
        ),
        (
            "echo_unknown",
            args_of(&[slot_unlisted_enum("X", "Y")]),
            "unknown enum",
        ),
        ("echo_unknown", args_of(&[slot_host_fn(1)]), "host function"),
        ("echo_int", trunc_int, "input ends early"),
        ("echo_null", null_trailing, "trailing bytes"),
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

    // Alloc refusal with bad field type reports field name via last_error.
    let pid = h.type_id("Person");
    let rc = h.try_alloc(
        pid,
        &args_of(&[
            slot_str("Ada"),
            slot_str("not-an-int"),
            slot_null(),
            slot_null(),
            slot_null(),
        ]),
    );
    assert_ne!(rc, OK);
    let err = h.last_error();
    assert!(
        err["message"]
            .as_str()
            .unwrap_or("")
            .contains("field `age`"),
        "{err}"
    );

    let r = h.run("echo_bool", &args_of(&[vec![SLOT_BOOL, 9]]));
    assert_eq!(r.0, REFUSED);
}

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
    let cid = h.type_id("Color");
    let valid: Vec<(&str, Vec<u8>)> = vec![
        ("echo_int", args_of(&[slot_int(42)])),
        ("echo_string", args_of(&[slot_str("Ada")])),
        ("echo_bigint", args_of(&[slot_bigint(false, &[1, 2, 3])])),
        ("echo_bytes", args_of(&[slot_bytes(&[1, 2, 3, 4])])),
        ("echo_color", args_of(&[slot_enum(cid, 1)])),
        ("with_default", args_of(&[slot_int(1), slot_int(2)])),
        ("echo_unknown", args_of(&[slot_str("hello")])),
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
        if r.0 == RETURNED && r.1.first() == Some(&SLOT_REF_HANDLE) {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
    }
}

#[test]
fn deep_graphs_and_cycles_cross_as_handles() {
    let (_g, h) = host();
    let base = handle_stats(&h);

    // Format v7 lifts the v5 depth limit: deep lists and chains cross as handles in O(1).
    let (st, bytes) = h.sync("deep", &args_of(&[slot_int(300)]));
    assert_eq!(st, RETURNED, "{}", String::from_utf8_lossy(&bytes));
    let (mut cur_h, kind, _) = read_ref_handle(&bytes);
    assert_eq!(kind, KIND_LIST);
    for _ in 0..300 {
        assert_eq!(h.s.list_len(cur_h), 1);
        let item = h.s.list_get(cur_h, 0);
        assert_eq!(h.release(cur_h), OK);
        if item[0] == SLOT_REF_HANDLE {
            let (next_h, k, _) = read_ref_handle(&item);
            assert_eq!(k, KIND_LIST);
            cur_h = next_h;
        } else {
            assert_eq!(item, slot_int(0));
            cur_h = 0;
        }
    }
    assert_eq!(cur_h, 0);

    let (st, bytes) = h.sync("chain", &args_of(&[slot_int(1000)]));
    assert_eq!(st, RETURNED, "{}", String::from_utf8_lossy(&bytes));
    let nid = h.type_id("Node");
    let (chain_h, kind, tid) = read_ref_handle(&bytes);
    assert_eq!((kind, tid), (KIND_INSTANCE, nid));
    assert_eq!(read_slot_str(&h.s.field_get(chain_h, nid, 0)), "999");
    assert_eq!(h.release(chain_h), OK);

    // Cycles cross cleanly as live handles with 1:1 identity and cycle-safe repr!
    let (st, bytes) = h.sync("cyclic", &no_args());
    assert_eq!(st, RETURNED, "{}", String::from_utf8_lossy(&bytes));
    let (cyc_h, kind, _) = read_ref_handle(&bytes);
    assert_eq!(kind, KIND_LIST);
    assert_eq!(h.s.list_len(cyc_h), 1);
    let self_bytes = h.s.list_get(cyc_h, 0);
    let (self_h, self_kind, _) = read_ref_handle(&self_bytes);
    assert_eq!(self_kind, KIND_LIST);
    assert_eq!(
        self_h, cyc_h,
        "cyclic self-reference has 1:1 handle identity"
    );
    let repr = h.repr(cyc_h);
    assert!(repr.contains("<cycle>"), "repr={repr}");
    assert_eq!(h.release(self_h), OK);
    assert_eq!(h.release(cyc_h), OK);

    assert_eq!(handle_stats(&h), base);
}

#[test]
fn throw_panic_and_exit() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    for sync in [true, false] {
        let call = |f: &str, args: Vec<u8>| {
            if sync {
                h.sync(f, &args)
            } else {
                h.run(f, &args)
            }
        };
        let r = call("throws_boom", args_of(&[slot_int(42)]));
        assert_eq!(r.0, THREW);
        let mut rd = Rd::new(&r.1);
        let v = h.dec_slot(&mut rd, true);
        assert_eq!(v["class"], "Boom", "{v}");
        assert_eq!(v["fields"], json!({ "code": 42, "msg": "kaboom" }), "{v}");
        check_trace(&mut rd, "throws_boom");

        let r = call("panics", no_args());
        assert_eq!(r.0, PANICKED, "{}", text(&r));
        let mut rd = Rd::new(&r.1);
        let v = h.dec_slot(&mut rd, false);
        assert_eq!(v["fields"]["message"], "bad", "{v}");

        let r = call("divide", args_of(&[slot_int(1), slot_int(0)]));
        assert_eq!(r.0, PANICKED, "{}", text(&r));
        let mut rd = Rd::new(&r.1);
        let v = h.dec_slot(&mut rd, false);
        assert_eq!(
            v,
            json!({ "class": "baml.panics.DivisionByZero", "fields": { "dividend": 1 } })
        );
        check_trace(&mut rd, "divide");

        let r = call("exits", args_of(&[slot_int(7)]));
        assert_eq!(
            (r.0, &r.1),
            (EXITED, &7i64.to_le_bytes().to_vec()),
            "{}",
            text(&r)
        );
    }
    assert_eq!(handle_stats(&h), base);
}

#[test]
fn runtime_panics_are_classes() {
    let (_g, h) = host();
    let panic_of = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, PANICKED, "{f}: {}", text(&r));
        let mut rd = Rd::new(&r.1);
        h.dec_slot(&mut rd, false)
    };
    let v = panic_of("oob", args_of(&[slot_int(7)]));
    assert_eq!(
        v,
        json!({ "class": "baml.panics.IndexOutOfBounds", "fields": { "index": 7, "length": 3 } })
    );
    let v = panic_of("missing_key", args_of(&[slot_str("zz")]));
    assert_eq!(
        v,
        json!({ "class": "baml.panics.MapKeyNotFound", "fields": { "key": "zz" } })
    );
    let v = panic_of("divide", args_of(&[slot_int(1), slot_int(0)]));
    assert_eq!(v["class"], "baml.panics.DivisionByZero", "{v}");
    for msg in [
        "DivisionByZero",
        "StackOverflow: fake",
        "IndexOutOfBounds: index 1 out of range for length 0",
    ] {
        let r = h.sync("throw_str", &args_of(&[slot_str(msg)]));
        assert_eq!(r.0, THREW, "{}", text(&r));
        let mut rd = Rd::new(&r.1);
        assert_eq!(h.dec_slot(&mut rd, false), json!(msg));
    }
}

/// Reads the BAML stack trace, which names `fn_name` and ends the bytes.
fn check_trace(rd: &mut Rd<'_>, fn_name: &str) {
    let frames = rd.u32();
    assert!(frames >= 1, "expected stack trace frames, got {frames}");
    let mut trace = Vec::new();
    for _ in 0..frames {
        trace.push(rd.str());
    }
    assert!(
        trace.iter().any(|f| f.contains(fn_name)),
        "expected stack trace to mention `{fn_name}`, got {trace:?}"
    );
    assert!(rd.done(), "unexpected trailing bytes: {:?}", &rd.b[rd.p..]);
}

/// Thrown values cross as flat Format v7 slots followed by the BAML stack trace.
#[test]
fn thrown_values_carry_flat_slots_and_trace() {
    let (_g, h) = host();
    let r = h.sync("throw_ou", &args_of(&[slot_int(7)]));
    assert_eq!(r.0, THREW, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    assert_eq!(h.dec_slot(&mut rd, true), json!(7));
    check_trace(&mut rd, "throw_ou");

    let r = h.sync("throw_ou", &args_of(&[slot_bool(true)]));
    assert_eq!(r.0, THREW, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    assert_eq!(h.dec_slot(&mut rd, true), json!(true));
    check_trace(&mut rd, "throw_ou");

    let r = h.sync("throw_lists", &args_of(&[slot_bool(true)]));
    assert_eq!(r.0, THREW, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    assert_eq!(h.dec_slot(&mut rd, true), json!([]));
    check_trace(&mut rd, "throw_lists");

    let r = h.sync("throw_lists", &args_of(&[slot_bool(false)]));
    assert_eq!(r.0, THREW, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    assert_eq!(h.dec_slot(&mut rd, true), json!(["a"]));
    check_trace(&mut rd, "throw_lists");
}

#[test]
fn union_rule() {
    let (_g, h) = host();
    let one = |f: &str, args: Vec<u8>| h.returned(f, h.sync(f, &args));
    assert_eq!(one("u_int_float", args_of(&[slot_int(3)])), json!(3));
    assert_eq!(one("u_float_str", args_of(&[slot_int(3)])), json!(3.0));
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    assert_eq!(
        one("u_list_str", args_of(&[slot_handle(int_list)])),
        json!([1, 2])
    );
    assert_eq!(one("u_float_unknown", args_of(&[slot_int(3)])), json!(3));
    assert_eq!(
        one("u_lists", args_of(&[slot_handle(int_list)])),
        json!([1, 2])
    );
    assert_eq!(h.release(int_list), OK);

    let fl_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"float"}}"#,
        &args_of(&[slot_float(1.5)]),
    );
    assert_eq!(
        one("u_lists", args_of(&[slot_handle(fl_list)])),
        json!([1.5])
    );
    assert_eq!(h.release(fl_list), OK);

    // Concrete class handles disambiguate Note | Tag and Ua | Ub cleanly.
    let note_tid = h.type_id("Note");
    let tag_tid = h.type_id("Tag");
    let tag_h = h.alloc(tag_tid, &args_of(&[slot_str("hi")]));
    assert_eq!(
        one("u_note_tag", args_of(&[slot_handle(tag_h)])),
        json!({ "class": "Tag", "fields": { "text": "hi" } })
    );
    assert_eq!(h.release(tag_h), OK);

    let note_h = h.alloc(note_tid, &args_of(&[slot_str("hi"), slot_str("m")]));
    assert_eq!(
        one("u_note_tag", args_of(&[slot_handle(note_h)])),
        json!({ "class": "Note", "fields": { "text": "hi", "meta": "m" } })
    );
    assert_eq!(h.release(note_h), OK);

    assert_eq!(
        one("u_color_int", args_of(&[slot_str("Green")])),
        json!({ "enum": "Color", "variant": "Green" })
    );
    assert_eq!(one("u_opts", args_of(&[slot_null()])), Json::Null);

    let ub_tid = h.type_id("Ub");
    let ub_h = h.alloc(ub_tid, &args_of(&[slot_int(5)]));
    assert_eq!(
        one("u_amb", args_of(&[slot_handle(ub_h)])),
        json!({ "class": "Ub", "fields": { "n": 5 } })
    );
    assert_eq!(h.release(ub_h), OK);

    // Unrelated handle type is refused.
    let addr_h = h.alloc_address("x", 1);
    let r = h.sync("u_note_tag", &args_of(&[slot_handle(addr_h)]));
    assert_eq!(r.0, REFUSED);
    assert_eq!(h.release(addr_h), OK);
}

#[test]
fn union_rule_follows_the_sdk() {
    let (_g, h) = host();
    let float_of = |i: i64| h.sync("u_float_str", &args_of(&[slot_int(i)]));
    for i in [(1i64 << 53) + 1, i64::MAX, i64::MAX - 1] {
        let r = float_of(i);
        assert_eq!(r.0, REFUSED, "{i}: {}", text(&r));
    }
    for (i, f) in [
        (1i64 << 53, 9_007_199_254_740_992.0),
        (i64::MIN, -9_223_372_036_854_775_808.0),
        (-7, -7.0),
    ] {
        assert_eq!(h.returned("u_float_str", float_of(i)), json!(f), "{i}");
    }

    // Typed handles carry exact element types (H8 runtime invariance).
    let is_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}"#,
        &args_of(&[slot_int(1), slot_str("a")]),
    );
    assert_eq!(
        h.returned(
            "u_nat_lists",
            h.sync("u_nat_lists", &args_of(&[slot_handle(is_list)]))
        ),
        json!([1, "a"])
    );
    assert_eq!(
        h.returned(
            "u_fl_is",
            h.sync("u_fl_is", &args_of(&[slot_handle(is_list)]))
        ),
        json!([1, "a"])
    );
    assert_eq!(
        h.returned(
            "u_is_fl",
            h.sync("u_is_fl", &args_of(&[slot_handle(is_list)]))
        ),
        json!([1, "a"])
    );
    assert_eq!(
        h.returned(
            "u_is_i",
            h.sync("u_is_i", &args_of(&[slot_handle(is_list)]))
        ),
        json!([1, "a"])
    );
    // An int[] handle is refused for float[] | (int | string)[] (invariance),
    // but accepted for (int | string)[] | int[].
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1)]),
    );
    assert_eq!(
        h.sync("u_fl_is", &args_of(&[slot_handle(int_list)])).0,
        REFUSED
    );
    assert_eq!(
        h.sync("u_is_fl", &args_of(&[slot_handle(int_list)])).0,
        REFUSED
    );
    assert_eq!(
        h.returned(
            "u_is_i",
            h.sync("u_is_i", &args_of(&[slot_handle(int_list)]))
        ),
        json!([1])
    );
    assert_eq!(h.release(is_list), OK);
    assert_eq!(h.release(int_list), OK);

    // List vs Tuple handles are distinct kinds.
    let list2 = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(7), slot_int(8)]),
    );
    let tup2 = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"},{"kind":"int"}]}"#,
        &args_of(&[slot_int(7), slot_int(8)]),
    );
    for name in ["u_lt", "u_tl"] {
        assert_eq!(
            h.returned(name, h.sync(name, &args_of(&[slot_handle(list2)]))),
            json!([7, 8]),
            "{name} list"
        );
        assert_eq!(
            h.returned(name, h.sync(name, &args_of(&[slot_handle(tup2)]))),
            json!({ "tuple": [7, 8] }),
            "{name} tuple"
        );
    }
    let hlt_tid = h.type_id("Hlt");
    let hlt_l = h.alloc(hlt_tid, &args_of(&[slot_handle(list2)]));
    let hlt_t = h.alloc(hlt_tid, &args_of(&[slot_handle(tup2)]));
    assert_eq!(
        h.returned(
            "u_lt_field",
            h.sync("u_lt_field", &args_of(&[slot_handle(hlt_l)]))
        )["fields"]["v"],
        json!([7, 8])
    );
    assert_eq!(
        h.returned(
            "u_lt_field",
            h.sync("u_lt_field", &args_of(&[slot_handle(hlt_t)]))
        )["fields"]["v"],
        json!({ "tuple": [7, 8] })
    );
    assert_eq!(h.release(hlt_l), OK);
    assert_eq!(h.release(hlt_t), OK);

    let elems_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"list","of":{"kind":"int"}},{"kind":"tuple","items":[{"kind":"int"},{"kind":"int"}]}]}}"#,
        &args_of(&[slot_handle(list2), slot_handle(tup2)]),
    );
    assert_eq!(
        h.returned(
            "u_lt_elems",
            h.sync("u_lt_elems", &args_of(&[slot_handle(elems_h)]))
        ),
        json!([[7, 8], { "tuple": [7, 8] }])
    );
    assert_eq!(h.release(elems_h), OK);
    assert_eq!(h.release(list2), OK);
    assert_eq!(h.release(tup2), OK);
}

#[test]
fn nested_unions_and_optionals_cross_flat() {
    let (_g, h) = host();
    assert_eq!(
        h.sync("opt_union", &args_of(&[slot_int(7)])),
        (RETURNED, slot_int(7))
    );
    assert_eq!(
        h.sync("opt_union", &args_of(&[slot_null()])),
        (RETURNED, slot_null())
    );
    for f in ["union_opt_member", "alias_ou", "null_nested"] {
        assert_eq!(h.sync(f, &args_of(&[slot_int(7)])), (RETURNED, slot_int(7)));
        assert_eq!(
            h.sync(f, &args_of(&[slot_bool(true)])),
            (RETURNED, slot_bool(true))
        );
        assert_eq!(h.sync(f, &args_of(&[slot_null()])), (RETURNED, slot_null()));
    }
    for f in ["union_opt_member", "alias_ou"] {
        assert_eq!(
            h.sync(f, &args_of(&[slot_str("a")])),
            (RETURNED, slot_str("a"))
        );
    }
    let hou_tid = h.type_id("HoldsOU");
    let hou_h = h.alloc(hou_tid, &args_of(&[slot_bool(false)]));
    assert_eq!(
        h.returned(
            "holds_ou",
            h.sync("holds_ou", &args_of(&[slot_handle(hou_h)]))
        ),
        json!({ "class": "HoldsOU", "fields": { "v": false } })
    );
    assert_eq!(h.release(hou_h), OK);

    let list_ou_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"optional","of":{"kind":"union","members":[{"kind":"bool"},{"kind":"int"},{"kind":"string"}]}}}"#,
        &args_of(&[slot_int(7), slot_bool(true), slot_null()]),
    );
    assert_eq!(
        h.returned(
            "list_ou",
            h.sync("list_ou", &args_of(&[slot_handle(list_ou_h)]))
        ),
        json!([7, true, null])
    );
    assert_eq!(h.release(list_ou_h), OK);

    assert_eq!(
        h.sync("dup_member", &args_of(&[slot_bool(true)])),
        (RETURNED, slot_bool(true))
    );
    assert_eq!(
        h.sync("alias_dup", &args_of(&[slot_int(7)])),
        (RETURNED, slot_int(7))
    );
    assert_eq!(
        h.sync("alias_dup", &args_of(&[slot_bool(true)])),
        (RETURNED, slot_bool(true))
    );
}

#[test]
fn typed_list_handles_disambiguate_union_members() {
    let (_g, h) = host();
    let empty_int = h.alloc_typed(r#"{"kind":"list","of":{"kind":"int"}}"#, &no_args());
    let empty_str = h.alloc_typed(r#"{"kind":"list","of":{"kind":"string"}}"#, &no_args());
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(4), slot_int(5)]),
    );
    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(empty_int)]))
        ),
        json!([])
    );
    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(empty_str)]))
        ),
        json!([])
    );
    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(int_list)]))
        ),
        json!([4, 5])
    );
    let bool_list = h.alloc_typed(r#"{"kind":"list","of":{"kind":"bool"}}"#, &no_args());
    assert_eq!(
        h.sync("echo_lists", &args_of(&[slot_handle(bool_list)])).0,
        REFUSED
    );
    for lh in [empty_int, empty_str, int_list, bool_list] {
        assert_eq!(h.release(lh), OK);
    }
}

#[test]
fn class_inside_union_crosses_as_handle() {
    let (_g, h) = host();
    let cm_tid = h.type_id("Cm");
    let cm_h = h.alloc(cm_tid, &args_of(&[slot_int(7)]));
    assert_eq!(
        h.returned("u_cm", h.sync("u_cm", &args_of(&[slot_handle(cm_h)]))),
        json!({ "class": "Cm", "fields": { "v": 7 } })
    );
    assert_eq!(h.release(cm_h), OK);
}

#[test]
fn union_results_preserve_runtime_container_type() {
    let (_g, h) = host();
    let ints_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    let opt_ints_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"optional","of":{"kind":"int"}}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    let (st, b) = h.sync("rt_lists", &args_of(&[slot_handle(ints_h)]));
    assert_eq!(st, RETURNED);
    let (ret_h, _, _) = read_ref_handle(&b);
    assert_eq!(ret_h, ints_h);
    assert_eq!(h.release(ret_h), OK);

    let (st, b) = h.sync("rt_lists", &args_of(&[slot_handle(opt_ints_h)]));
    assert_eq!(st, RETURNED);
    let (ret_h, _, _) = read_ref_handle(&b);
    assert_eq!(ret_h, opt_ints_h);
    assert_eq!(h.release(ret_h), OK);
    assert_eq!(h.release(ints_h), OK);
    assert_eq!(h.release(opt_ints_h), OK);

    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_int(3));
    let m1 = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &mp,
    );
    let m2 = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"optional","of":{"kind":"int"}}}"#,
        &mp,
    );
    assert_eq!(
        h.returned("rt_maps", h.sync("rt_maps", &args_of(&[slot_handle(m1)]))),
        json!({ "map": [["k", 3]] })
    );
    assert_eq!(
        h.returned("rt_maps", h.sync("rt_maps", &args_of(&[slot_handle(m2)]))),
        json!({ "map": [["k", 3]] })
    );
    assert_eq!(h.release(m1), OK);
    assert_eq!(h.release(m2), OK);

    assert_eq!(
        h.returned("rt_built", h.sync("rt_built", &no_args())),
        json!([1, 2])
    );
}

#[test]
fn big_bigint_literals() {
    let (_g, h) = host();
    let v = h.returned("big_lit", h.sync("big_lit", &no_args()));
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 128] }),
        "{v}"
    );
    let v = h.returned("big_neg_lit", h.sync("big_neg_lit", &no_args()));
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
    let r = h.sync("lit_big", &args_of(&[slot_bigint(false, &[5])]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, slot_bigint(false, &[5]));
    let r = h.sync("lit_big", &args_of(&[slot_bigint(false, &[6])]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("expected 5n"), "{}", text(&r));
    let r = h.sync("pick_big", &args_of(&[slot_bool(false)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, slot_bigint(false, &[2]));
}

#[test]
fn opaque_objects_cross_as_handles() {
    let (_g, h) = host();
    let before = h.stats()["handles"].as_u64().unwrap();
    let cancelled = |x: u64, how: &str| {
        let args = args_of(&[slot_handle(x)]);
        let r = if how == "async" {
            h.run("tok_cancelled", &args)
        } else {
            h.sync("tok_cancelled", &args)
        };
        h.returned("tok_cancelled", r)
    };
    let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    assert_ne!(d, 0);
    assert_eq!(h.stats()["handles"].as_u64().unwrap(), before + 1);
    for _ in 0..3 {
        assert_eq!(cancelled(d, "sync"), json!(false));
    }
    assert_eq!(cancelled(d, "async"), json!(false));
    let d2 = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    assert_ne!(d, d2);
    let v = h.returned("toks", h.sync("toks", &args_of(&[slot_int(3)])));
    let hs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(hs.len(), 3);
    for (i, &x) in hs.iter().enumerate() {
        assert_eq!(cancelled(x, "sync"), json!(i % 2 == 1), "token {i}");
        assert_eq!(h.release(x), OK);
    }
    assert_eq!(h.release(d2), OK);
    assert_eq!(h.release(d2), UNKNOWN_HANDLE);
    let r = h.sync("tok_cancelled", &args_of(&[slot_handle(d2)]));
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("is unknown or was released"),
        "{}",
        text(&r)
    );
    let d3 = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    assert_ne!(d3, d2);
    assert_eq!(
        h.sync("tok_cancelled", &args_of(&[slot_handle(d2)])).0,
        REFUSED
    );
    let r = h.sync("echo_person", &args_of(&[slot_handle(d3)]));
    assert_eq!(r.0, REFUSED);
    let v = h.returned("token_unknown", h.sync("token_unknown", &no_args()));
    let d4 = handle_of(&v);
    assert_eq!(v["class"], "baml.spawn.CancelToken", "{v}");
    let v = h.returned(
        "echo_unknown",
        h.sync("echo_unknown", &args_of(&[slot_handle(d4)])),
    );
    let d5 = handle_of(&v);
    assert_eq!(d4, d5, "the same object comes back under the same id");
    assert_eq!(cancelled(d5, "sync"), json!(false));
    for x in [d, d3, d4, d5] {
        assert_eq!(h.release(x), OK);
    }
    assert_eq!(h.stats()["handles"].as_u64().unwrap(), before);
}

#[test]
fn many_handles_survive_collections() {
    let (_g, h) = host();
    let v = h.returned("toks", h.sync("toks", &args_of(&[slot_int(500)])));
    let hs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    for i in 0..50 {
        let (st, bytes) = h.sync("chain", &args_of(&[slot_int(50 + i)]));
        assert_eq!(st, RETURNED);
        let (ch, _, _) = read_ref_handle(&bytes);
        assert_eq!(h.release(ch), OK);
    }
    for (i, &x) in hs.iter().enumerate().step_by(37) {
        let v = h.returned(
            "tok_cancelled",
            h.sync("tok_cancelled", &args_of(&[slot_handle(x)])),
        );
        assert_eq!(v, json!(i % 2 == 1), "handle {i}");
    }
    for &x in &hs {
        assert_eq!(h.release(x), OK);
    }
}

#[test]
fn host_values_cross_in_every_position() {
    let (_g, h) = host();
    let r = h.sync("hv_echo", &args_of(&[slot_host_value(77)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(r.1, slot_host_value(77));

    let hv_list_ty = r#"{"kind":"list","of":{"kind":"host_value"}}"#;
    let list_h = h.alloc_typed(
        hv_list_ty,
        &args_of(&[slot_host_value(1), slot_host_value(2), slot_host_value(1)]),
    );
    let v = h.returned(
        "hv_list",
        h.sync("hv_list", &args_of(&[slot_handle(list_h)])),
    );
    assert_eq!(
        v,
        json!([{"host_value": 1}, {"host_value": 2}, {"host_value": 1}])
    );
    assert_eq!(h.release(list_h), OK);

    let r = h.sync("hv_opt", &args_of(&[slot_host_value(5)]));
    assert_eq!(r, (RETURNED, slot_host_value(5)));
    let r = h.sync("hv_opt", &args_of(&[slot_null()]));
    assert_eq!(r, (RETURNED, slot_null()));

    let list2 = h.alloc_typed(
        hv_list_ty,
        &args_of(&[slot_host_value(5), slot_host_value(6)]),
    );
    assert_eq!(
        h.sync("hv_count", &args_of(&[slot_handle(list2)])),
        (RETURNED, slot_int(2))
    );
    assert_eq!(h.release(list2), OK);

    let r = h.sync("echo_unknown", &args_of(&[slot_host_value(9)]));
    assert_eq!(r, (RETURNED, slot_host_value(9)));
    let r = h.run("hv_echo", &args_of(&[slot_host_value(78)]));
    assert_eq!(r, (RETURNED, slot_host_value(78)));

    let r = h.sync("hv_echo", &args_of(&[slot_int(1)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("expected baml.host.Value"),
        "{}",
        text(&r)
    );

    let slots300: Vec<Vec<u8>> = (0..300u64).map(|t| slot_host_value(1000 + t)).collect();
    let list300 = h.alloc_typed(hv_list_ty, &args_of(&slots300));
    let v = h.returned(
        "hv_list",
        h.sync("hv_list", &args_of(&[slot_handle(list300)])),
    );
    assert_eq!(v.as_array().unwrap().len(), 300);
    assert_eq!(v[299], json!({"host_value": 1299}));
    assert_eq!(h.release(list300), OK);
}

#[test]
fn generic_instances_are_read() {
    let (_g, h) = host();
    let v = h.returned("box_int", h.sync("box_int", &args_of(&[slot_int(5)])));
    assert_eq!(v["fields"], json!({ "value": 5 }), "{v}");
}

#[test]
fn scanner_agrees_with_the_decoder() {
    let (_g, h) = host();
    let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    let r = h.sync("echo_unknown", &args_of(&[slot_handle(d)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let (ret_h, _, _) = read_ref_handle(&r.1);
    assert_eq!(ret_h, d);
    assert_eq!(h.release(ret_h), OK);
    let r = h.sync("echo_unknown", &args_of(&[slot_host_value(42)]));
    assert_eq!(r, (RETURNED, slot_host_value(42)));
    assert_eq!(h.release(d), OK);
}

#[test]
fn generic_instance_results() {
    let (_g, h) = host();
    let v = h.returned("box_of", h.sync("box_of", &args_of(&[slot_int(5)])));
    assert_eq!(v["class"], "Box");
    assert_eq!(v["fields"], json!({ "value": 5 }));
}

#[test]
fn generic_instances_are_built_with_their_type_arguments() {
    let (_g, h) = host();
    let box_tid = h.type_id("Box");
    let box_int_ty =
        json!({"kind":"class","id":box_tid,"name":"Box","args":[{"kind":"int"}]}).to_string();
    let bh = h.alloc_typed(&box_int_ty, &args_of(&[slot_int(41)]));
    let r = h.sync("unbox", &args_of(&[slot_handle(bh)]));
    assert_eq!(r, (RETURNED, slot_int(41)));
    assert_eq!(h.release(bh), OK);

    let (st, bytes) = h.sync("box_of", &args_of(&[slot_int(5)]));
    assert_eq!(st, RETURNED);
    let (bh2, kind, rtid) = read_ref_handle(&bytes);
    assert_eq!(kind, KIND_INSTANCE);
    assert_eq!(h.handle_type_id(bh2), box_tid);
    assert_ne!(rtid, u32::MAX);
    assert_eq!(
        h.sync("unbox", &args_of(&[slot_handle(bh2)])),
        (RETURNED, slot_int(5))
    );
    assert_eq!(h.release(bh2), OK);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn one_host_call(
    h: &H,
    name: &str,
    extra_slots: &[Vec<u8>],
    status: u32,
    reply: &[u8],
) -> (u32, Vec<u8>) {
    let mut slots = vec![slot_host_fn(77)];
    slots.extend(extra_slots.iter().cloned());
    let args = args_of(&slots);
    let id = h.s.start_call(name, &args);
    let (ev, _) = h.next_event();
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 77));
    let rc = unsafe { (h.s.api.host_reply)(ev.reply, status, reply.as_ptr(), reply.len()) };
    assert_eq!(rc, OK);
    let (ev, bytes) = h.next_event();
    assert_eq!((ev.kind, ev.call), (EVENT_FINISHED, id));
    (ev.status, bytes)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_reply_statuses() {
    let (_g, h) = host();
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 0, &slot_int(41));
    assert_eq!(r, (RETURNED, slot_int(41)));

    let boom = slot_str("boom");
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 3, &boom);
    assert_eq!(r.0, PANICKED);
    assert!(r.1.starts_with(&boom));

    let r = one_host_call(&h, "cb_catch", &[], 3, &boom);
    assert_eq!(r.0, PANICKED, "{}", text(&r));

    let dbz = panic_record("baml.panics.DivisionByZero", &[]);
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 3, &dbz);
    assert_eq!(r.0, PANICKED);
    assert!(r.1.starts_with(&dbz));

    let oob = panic_record(
        "baml.panics.IndexOutOfBounds",
        &[("index", slot_int(4)), ("length", slot_int(1))],
    );
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 3, &oob);
    assert_eq!(r.0, PANICKED);
    assert!(r.1.starts_with(&oob));
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 3, &oob);
    assert_eq!(r.0, PANICKED);
    assert!(r.1.starts_with(&oob));

    let p_h = h.alloc_person("A", 1, &[], "s", 1, None);
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 3, &slot_handle(p_h));
    assert_eq!(r.0, PANICKED);
    let mut rd = Rd::new(&r.1);
    let v = h.dec_slot(&mut rd, false);
    assert_eq!(v["class"], "baml.panics.HostContractViolation", "{v}");
    assert!(
        v["fields"]["message"]
            .as_str()
            .unwrap()
            .contains("a panic handle must refer to a string"),
        "{v}"
    );
    assert_eq!(h.release(p_h), OK);

    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 9, &[]);
    assert_eq!(r.0, PANICKED);
    let mut rd = Rd::new(&r.1);
    let v = h.dec_slot(&mut rd, false);
    assert!(
        v["fields"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown status 9"),
        "{v}"
    );

    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 0, &[SLOT_INT, 1]);
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    let v = h.dec_slot(&mut rd, false);
    let msg = v["fields"]["message"].as_str().unwrap();
    assert!(msg.contains("input ends early"), "{v}");
    assert!(msg.contains("host function 77: "), "{v}");
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_reply_threw_is_caught() {
    let (_g, h) = host();
    let r = one_host_call(&h, "cb_catch", &[], 1, &slot_str("s"));
    assert_eq!(r, (RETURNED, slot_str("caught")));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn contract_violations_are_instances() {
    let (_g, h) = host();
    let r = one_host_call(&h, "cb_apply", &[slot_int(20)], 0, &[SLOT_INT, 1]);
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    let v = h.dec_slot(&mut rd, false);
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn concurrent_host_calls_survive_collections() {
    const CALLS: u64 = 4;
    const N: i64 = 40;
    let (_g, h) = host();
    let mut ids = Vec::new();
    for c in 0..CALLS {
        let args = args_of(&[slot_host_fn(100 + c), slot_int(N)]);
        ids.push(h.s.start_call("cb_many", &args));
    }
    let mut done = std::collections::HashMap::new();
    while done.len() < ids.len() {
        let (ev, bytes) =
            h.s.next_event(std::time::Duration::from_secs(60))
                .expect("an event");
        match ev.kind {
            EVENT_HOST_CALL => {
                let mut r = Rd::new(&bytes);
                assert_eq!((r.u32(), r.u8()), (1, SLOT_INT));
                let x = r.i64();
                let reply = slot_int(x * 1000 + ev.host_fn as i64);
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
        let v = h.returned("cb_many", (*status, bytes.clone()));
        let want: Vec<Json> = (0..N).map(|i| json!(i * 1000 + 100 + c as i64)).collect();
        assert_eq!(v, Json::Array(want), "call {c}");
    }
}

#[test]
fn runtime_rust_objects_cross_as_handles() {
    let (_g, h) = host();
    let r = h.sync("token_unknown", &no_args());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let v = h.returned("token_unknown", r);
    assert_eq!(v["class"], "baml.spawn.CancelToken", "{v}");
    assert_eq!(h.release(handle_of(&v)), OK);
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let id = h.s.start_call("cb_token", &args_of(&[slot_host_fn(90)]));
        let (ev, bytes) = h.next_event();
        assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 90));
        let mut r = Rd::new(&bytes);
        assert_eq!(r.u32(), 1);
        let (handle, kind, tid) = read_ref_handle(&bytes[4..]);
        assert_eq!(kind, KIND_OBJECT);
        assert_eq!(tid, h.type_id("baml.spawn.CancelToken"));
        let reply = slot_handle(handle);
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
            slot_bool(true),
            "the token cancelled through the handle is the same object"
        );
        assert_eq!(h.release(handle), OK);
    }
}

#[test]
fn deep_values_round_trip_on_every_path() {
    let (_g, h) = host();
    let base = handle_stats(&h);

    // Build a 260-deep nested unknown[] list via handle alloc and verify sync/async echo.
    let mut cur = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"unknown"}}"#,
        &args_of(&[slot_int(1)]),
    );
    for _ in 0..260 {
        let next = h.alloc_typed(
            r#"{"kind":"list","of":{"kind":"unknown"}}"#,
            &args_of(&[slot_handle(cur)]),
        );
        assert_eq!(h.release(cur), OK);
        cur = next;
    }
    for sync in [true, false] {
        let r = if sync {
            h.sync("echo_unknown", &args_of(&[slot_handle(cur)]))
        } else {
            h.run("echo_unknown", &args_of(&[slot_handle(cur)]))
        };
        assert_eq!(r.0, RETURNED, "sync={sync}: {}", text(&r));
        let (ret_h, kind, _) = read_ref_handle(&r.1);
        assert_eq!((ret_h, kind), (cur, KIND_LIST));
        assert_eq!(h.release(ret_h), OK);
    }
    assert_eq!(h.release(cur), OK);

    for sync in [true, false] {
        let r = if sync {
            h.sync("deep", &args_of(&[slot_int(260)]))
        } else {
            h.run("deep", &args_of(&[slot_int(260)]))
        };
        assert_eq!(r.0, RETURNED, "deep(260) sync={sync}: {}", text(&r));
        let (dh, kind, _) = read_ref_handle(&r.1);
        assert_eq!(kind, KIND_LIST);
        assert_eq!(h.release(dh), OK);
    }
    assert_eq!(handle_stats(&h), base);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_replies_return_deep_handles() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let mut cur = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"unknown"}}"#,
        &args_of(&[slot_int(1)]),
    );
    for _ in 0..260 {
        let next = h.alloc_typed(
            r#"{"kind":"list","of":{"kind":"unknown"}}"#,
            &args_of(&[slot_handle(cur)]),
        );
        assert_eq!(h.release(cur), OK);
        cur = next;
    }
    let r = one_host_call(&h, "cb_unknown", &[], 0, &slot_handle(cur));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let (ret_h, kind, _) = read_ref_handle(&r.1);
    assert_eq!((ret_h, kind), (cur, KIND_LIST));
    assert_eq!(h.release(ret_h), OK);
    assert_eq!(h.release(cur), OK);
    assert_eq!(handle_stats(&h), base);
}

fn json_ok_values(h: &H) -> Vec<(&'static str, Vec<u8>, Vec<u64>)> {
    let (list_slot, list_hs) = h.enc_json_slot("baml.json.json", &json!([1]));
    let (map_slot, map_hs) = h.enc_json_slot("baml.json.json", &json!({"k": 1}));
    vec![
        ("null", slot_null(), vec![]),
        ("bool", slot_bool(true), vec![]),
        ("int", slot_int(7), vec![]),
        ("bigint", slot_bigint(false, &[9]), vec![]),
        ("float", slot_float(1.5), vec![]),
        ("string", slot_str("s"), vec![]),
        ("list", list_slot, list_hs),
        ("map", map_slot, map_hs),
    ]
}

fn json_bad_values(h: &H) -> Vec<(&'static str, Vec<u8>, Vec<u64>)> {
    let mut int_map_payload = 1u32.to_le_bytes().to_vec();
    int_map_payload.extend(slot_int(1));
    int_map_payload.extend(slot_int(1));
    let int_map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"int"},"value":{"kind":"int"}}"#,
        &int_map_payload,
    );
    let tup_h = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"}]}"#,
        &args_of(&[slot_int(1)]),
    );
    let addr_h = h.alloc_address("Elm", 3);
    vec![
        (
            "a map with an int key",
            slot_handle(int_map_h),
            vec![int_map_h],
        ),
        ("a tuple", slot_handle(tup_h), vec![tup_h]),
        ("bytes", slot_bytes(&[1]), vec![]),
        ("an instance", slot_handle(addr_h), vec![addr_h]),
        ("a host value", slot_host_value(5), vec![]),
    ]
}

fn wrap_in_json_lists(h: &H, depth: usize, slot: Vec<u8>, mut hs: Vec<u64>) -> (Vec<u8>, Vec<u64>) {
    let mut cur = slot;
    for _ in 0..depth {
        let list_h = h.alloc_typed(
            r#"{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}"#,
            &args_of(&[cur]),
        );
        for old in hs.drain(..) {
            assert_eq!(h.release(old), OK);
        }
        cur = slot_handle(list_h);
        hs.push(list_h);
    }
    (cur, hs)
}

#[test]
fn json_values_are_checked_at_every_depth() {
    let (_g, h) = host();
    for depth in [0usize, 1, 3] {
        for (what, slot, hs) in json_ok_values(&h) {
            let (wrapped, whs) = wrap_in_json_lists(&h, depth, slot, hs);
            let r = h.sync("echo_json", &args_of(&[wrapped]));
            assert_eq!(r.0, RETURNED, "{what} at depth {depth}: {}", text(&r));
            if r.1.first() == Some(&SLOT_REF_HANDLE) {
                let (rh, _, _) = read_ref_handle(&r.1);
                assert_eq!(h.release(rh), OK);
            }
            for x in whs {
                assert_eq!(h.release(x), OK);
            }
        }
        for (what, slot, hs) in json_bad_values(&h) {
            if depth == 0 {
                let r = h.sync("echo_json", &args_of(&[slot]));
                assert_eq!(r.0, REFUSED, "{what} at depth 0 was accepted");
            } else {
                // Attempting to allocate a json[] containing a bad value is rejected at alloc_typed.
                let rc = h.try_alloc_typed(
                    r#"{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}"#,
                    &args_of(&[slot]),
                );
                assert_ne!(rc, OK, "{what} at depth {depth} was accepted in json[]");
            }
            for x in hs {
                assert_eq!(h.release(x), OK);
            }
        }
    }
}

#[test]
fn json_values_are_checked_in_function_values_and_replies() {
    let (_g, h) = host();
    let f = handle_of(&h.returned("make_jfn", h.sync("make_jfn", &no_args())));
    let call = |slot: Vec<u8>| {
        let args = args_of(&[slot]);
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
        for (what, slot, hs) in json_ok_values(&h) {
            let (wrapped, whs) = wrap_in_json_lists(&h, depth, slot, hs);
            let r = call(wrapped);
            assert_eq!(
                r.0,
                RETURNED,
                "function value: {what} at depth {depth}: {}",
                text(&r)
            );
            if r.1.first() == Some(&SLOT_REF_HANDLE) {
                let (rh, _, _) = read_ref_handle(&r.1);
                assert_eq!(h.release(rh), OK);
            }
            for x in whs {
                assert_eq!(h.release(x), OK);
            }
        }
    }
    for (what, slot, hs) in json_bad_values(&h) {
        let r = call(slot);
        assert_eq!(r.0, REFUSED, "function value: {what} was accepted");
        for x in hs {
            assert_eq!(h.release(x), OK);
        }
    }
    assert_eq!(h.release(f), OK);

    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        for depth in [0usize, 1, 3] {
            for (what, slot, hs) in json_ok_values(&h) {
                let (wrapped, whs) = wrap_in_json_lists(&h, depth, slot, hs);
                let r = one_host_call(&h, "cb_json", &[], 0, &wrapped);
                assert_eq!(
                    r.0,
                    RETURNED,
                    "reply: {what} at depth {depth}: {}",
                    text(&r)
                );
                if r.1.first() == Some(&SLOT_REF_HANDLE) {
                    let (rh, _, _) = read_ref_handle(&r.1);
                    assert_eq!(h.release(rh), OK);
                }
                for x in whs {
                    assert_eq!(h.release(x), OK);
                }
            }
        }
        for (what, slot, hs) in json_bad_values(&h) {
            let r = one_host_call(&h, "cb_json", &[], 0, &slot);
            assert_eq!(r.0, PANICKED, "reply: {what} was accepted: {}", text(&r));
            let mut rd = Rd::new(&r.1);
            let v = h.dec_slot(&mut rd, false);
            assert_eq!(v["class"], "baml.panics.HostContractViolation", "{v}");
            for x in hs {
                assert_eq!(h.release(x), OK);
            }
        }
    }
}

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
    assert!(h.s.ids.contains_key("dur"));
    assert!(h.s.ids.contains_key("kind_of"));
}

type InstFn =
    unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;

fn instantiate(h: &H, name: &str, type_args: &str) -> (i32, u64, String) {
    let f: InstFn = unsafe { *lib().get(b"baml_lib_instantiate").unwrap() };
    let mut id = 0u64;
    let mut out = vec![0u8; 8192];
    let mut n = 0usize;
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

fn sync_id(h: &H, id: u64, args: &[u8]) -> (u32, Vec<u8>) {
    let mut out = vec![0u8; 1 << 16];
    let mut r = LibResult::default();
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
    if rc == TOO_SMALL {
        return (r.status, h.s.take_staged(r.call, r.len as usize));
    }
    assert_eq!(rc, OK, "call_sync of {id} returned {rc}");
    out.truncate(r.len as usize);
    (r.status, out)
}

#[test]
fn type_arguments_naming_a_recursive_alias_are_checked_at_every_depth() {
    let (_g, h) = host();
    let (rc, id, entry) = instantiate(
        &h,
        "ident",
        r#"[{"kind": "alias", "qualified_name": "baml.json.json"}]"#,
    );
    assert_eq!(rc, OK, "{entry}");
    let (rc, again, _) = instantiate(&h, "ident", r#"[{"kind": "alias", "name": "json"}]"#);
    assert_eq!((rc, again), (OK, id));
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(
        entry["params"][0]["type"],
        h.func("echo_json")["params"][0]["type"]
    );
    for depth in [0usize, 1, 3] {
        for (what, slot, hs) in json_ok_values(&h) {
            let (wrapped, whs) = wrap_in_json_lists(&h, depth, slot, hs);
            let r = sync_id(&h, id, &args_of(&[wrapped]));
            assert_eq!(r.0, RETURNED, "{what} at depth {depth}: {}", text(&r));
            if r.1.first() == Some(&SLOT_REF_HANDLE) {
                let (rh, _, _) = read_ref_handle(&r.1);
                assert_eq!(h.release(rh), OK);
            }
            for x in whs {
                assert_eq!(h.release(x), OK);
            }
        }
    }
    for (what, slot, hs) in json_bad_values(&h) {
        let r = sync_id(&h, id, &args_of(&[slot]));
        assert_eq!(r.0, REFUSED, "{what} was accepted");
        for x in hs {
            assert_eq!(h.release(x), OK);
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

fn token_reported(h: &H, token: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some((ev, _)) = h.s.next_event(std::time::Duration::from_millis(200))
            && ev.kind == EVENT_HOST_VALUE_DROPPED
            && ev.host_fn == token
        {
            return true;
        }
    }
    false
}

#[test]
fn scanner_agrees_with_the_decoder_on_instantiated_signatures() {
    let (_g, h) = host();
    let int = r#"{"kind": "int"}"#;
    let opt_int = r#"{"kind": "optional", "of": {"kind": "int"}}"#;
    let union = r#"{"kind": "union", "members": [{"kind": "int"}, {"kind": "string"}]}"#;
    let box_tid = h.type_id("Box");
    let optbox_tid = h.type_id("OptBox");

    let list_h = h.alloc_typed(
        &format!(r#"{{"kind":"list","of":{union}}}"#),
        &args_of(&[slot_int(1), slot_str("s")]),
    );
    let box_some_h = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{box_tid},"name":"Box","args":[{opt_int}]}}"#),
        &args_of(&[slot_int(5)]),
    );
    let box_none_h = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{box_tid},"name":"Box","args":[{opt_int}]}}"#),
        &args_of(&[slot_null()]),
    );
    let optbox_some_h = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{optbox_tid},"name":"OptBox","args":[{opt_int}]}}"#),
        &args_of(&[slot_int(6)]),
    );
    let optbox_none_h = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{optbox_tid},"name":"OptBox","args":[{opt_int}]}}"#),
        &args_of(&[slot_null()]),
    );

    let cases: Vec<(&str, String, Vec<u8>, Json)> = vec![
        ("g_opt", format!("[{opt_int}]"), slot_int(7), json!(7)),
        ("g_opt", format!("[{opt_int}]"), slot_null(), Json::Null),
        ("g_or_int", format!("[{int}]"), slot_int(9), json!(9)),
        (
            "g_list",
            format!("[{union}]"),
            slot_handle(list_h),
            json!([1, "s"]),
        ),
        (
            "g_box",
            format!("[{opt_int}]"),
            slot_handle(box_some_h),
            json!({"class": "Box", "fields": {"value": 5}}),
        ),
        (
            "g_box",
            format!("[{opt_int}]"),
            slot_handle(box_none_h),
            json!({"class": "Box", "fields": {"value": null}}),
        ),
        (
            "g_optbox",
            format!("[{opt_int}]"),
            slot_handle(optbox_some_h),
            json!({"class": "OptBox", "fields": {"value": 6}}),
        ),
        (
            "g_optbox",
            format!("[{opt_int}]"),
            slot_handle(optbox_none_h),
            json!({"class": "OptBox", "fields": {"value": null}}),
        ),
    ];
    for (i, (name, targs, x, want)) in cases.into_iter().enumerate() {
        let (rc, id, msg) = instantiate(&h, name, &targs);
        assert_eq!(rc, OK, "{name}{targs}: {msg}");
        let args = |token: u64, n_present: bool| {
            let n = if n_present {
                slot_int(1)
            } else {
                slot_omitted()
            };
            args_of(&[n, x.clone(), slot_host_value(token)])
        };
        let r = sync_id(&h, id, &args(100 + i as u64, true));
        assert_eq!(r.0, RETURNED, "{name}{targs} case {i}: {}", text(&r));
        let mut rd = Rd::new(&r.1);
        assert_eq!(h.dec_slot(&mut rd, true), want, "{name}{targs} case {i}");

        let token = 200 + i as u64;
        let r = sync_id(&h, id, &args(token, false));
        assert_eq!(r.0, REFUSED, "{name}{targs} case {i}");
        assert!(
            token_reported(&h, token),
            "{name}{targs} case {i}: token {token} of a refused call not reported"
        );
    }
    for ch in [list_h, box_some_h, box_none_h, optbox_some_h, optbox_none_h] {
        assert_eq!(h.release(ch), OK);
    }
}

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
    let jbox_tid = h.type_id("JBox");
    let jbox = h.type_def(u64::from(jbox_tid));
    assert_eq!(
        jbox["fields"][0]["type"],
        h.func("echo_json")["params"][0]["type"]
    );
    assert_eq!(jbox["fields"][1]["type"], jbox["fields"][0]["type"]);
    let mut token = 1000u64;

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

        for (i, s) in samples.iter().enumerate() {
            let j = &json_values[i % json_values.len()];
            let (plain_s, plain_hs) = h.enc_json_slot("baml.json.json", j);
            let (maybe_s, maybe_hs) = h.enc_json_slot("baml.json.json", j);
            let (val_s, val_hs) = h.enc_json_slot(alias, s);

            let (p0, p0_hs) = h.enc_json_slot("baml.json.json", j);
            let (p1, p1_hs) = h.enc_json_slot("baml.json.json", j);
            let plains_h = h.alloc_typed(
                r#"{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}"#,
                &args_of(&[p0, p1]),
            );
            for ch in p0_hs.into_iter().chain(p1_hs) {
                assert_eq!(h.release(ch), OK);
            }

            let (mk, mk_hs) = h.enc_json_slot("baml.json.json", j);
            let mut mp = 2u32.to_le_bytes().to_vec();
            mp.extend(slot_str("k"));
            mp.extend(mk);
            mp.extend(slot_str("z"));
            mp.extend(slot_null());
            let maybes_h = h.alloc_typed(
                r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"optional","of":{"kind":"alias","qualified_name":"baml.json.json"}}}"#,
                &mp,
            );
            for ch in mk_hs {
                assert_eq!(h.release(ch), OK);
            }

            let (v0, v0_hs) = h.enc_json_slot(alias, s);
            let values_h = h.alloc_typed(
                &json!({"kind":"list","of":{"kind":"optional","of":{"kind":"alias","qualified_name":alias}}}).to_string(),
                &args_of(&[v0, slot_null()]),
            );
            for ch in v0_hs {
                assert_eq!(h.release(ch), OK);
            }

            let (bk, bk_hs) = h.enc_json_slot(alias, s);
            let mut bp = 1u32.to_le_bytes().to_vec();
            bp.extend(slot_str("k"));
            bp.extend(bk);
            let by_key_h = h.alloc_typed(
                &json!({"kind":"map","key":{"kind":"string"},"value":{"kind":"optional","of":{"kind":"alias","qualified_name":alias}}}).to_string(),
                &bp,
            );
            for ch in bk_hs {
                assert_eq!(h.release(ch), OK);
            }

            let jbox_h = h.alloc_typed(
                &json!({"kind":"class","id":jbox_tid,"name":"JBox","args":[{"kind":"alias","qualified_name":alias}]}).to_string(),
                &args_of(&[
                    plain_s,
                    maybe_s,
                    val_s,
                    slot_handle(plains_h),
                    slot_handle(maybes_h),
                    slot_handle(values_h),
                    slot_handle(by_key_h),
                ]),
            );
            for ch in plain_hs
                .into_iter()
                .chain(maybe_hs)
                .chain(val_hs)
                .chain([plains_h, maybes_h, values_h, by_key_h])
            {
                assert_eq!(h.release(ch), OK);
            }

            let r = sync_id(
                &h,
                id,
                &args_of(&[slot_int(1), slot_handle(jbox_h), slot_host_value(token)]),
            );
            assert_eq!(r.0, RETURNED, "JBox<{alias}>: {}", text(&r));
            let mut rd = Rd::new(&r.1);
            let got = h.dec_slot(&mut rd, true);
            assert_eq!(H::unbox_map_json(&got["fields"]["value"]), *s);
            assert_eq!(H::unbox_map_json(&got["fields"]["plain"]), *j);

            let r = sync_id(
                &h,
                id,
                &args_of(&[
                    slot_omitted(),
                    slot_handle(jbox_h),
                    slot_host_value(token + 1),
                ]),
            );
            assert_eq!(r.0, REFUSED);
            assert!(token_reported(&h, token + 1));
            assert_eq!(h.release(jbox_h), OK);
            token += 2;
        }
    }

    for (base, alias, samples) in [
        ("json", "baml.json.json", &json_values[..]),
        ("tree", "DeepTree", &tree_values[..]),
        ("ujson", "UJson", &ujson_values[..]),
    ] {
        for shape in ["", "_list", "_map"] {
            let name = format!("opt_{base}{shape}");
            let f = h.func(&name);
            let ty = f["params"][1]["type"].clone();
            assert_eq!(f["returns"], ty, "{name}");
            assert_flat(&ty, &name);
            for s in samples {
                let (slot, hs) = match shape {
                    "" => h.enc_json_slot(alias, s),
                    "_list" => {
                        let (s0, h0) = h.enc_json_slot(alias, s);
                        let (s1, h1) = h.enc_json_slot(alias, s);
                        let lh = h.alloc_typed(
                            &json!({"kind":"list","of":{"kind":"optional","of":{"kind":"alias","qualified_name":alias}}}).to_string(),
                            &args_of(&[s0, slot_null(), s1]),
                        );
                        for ch in h0.into_iter().chain(h1) {
                            assert_eq!(h.release(ch), OK);
                        }
                        (slot_handle(lh), vec![lh])
                    }
                    _ => {
                        let (sk, hk) = h.enc_json_slot(alias, s);
                        let mut mp = 2u32.to_le_bytes().to_vec();
                        mp.extend(slot_str("k"));
                        mp.extend(sk);
                        mp.extend(slot_str("z"));
                        mp.extend(slot_null());
                        let mh = h.alloc_typed(
                            &json!({"kind":"map","key":{"kind":"string"},"value":{"kind":"optional","of":{"kind":"alias","qualified_name":alias}}}).to_string(),
                            &mp,
                        );
                        for ch in hk {
                            assert_eq!(h.release(ch), OK);
                        }
                        (slot_handle(mh), vec![mh])
                    }
                };
                let r = sync_id(
                    &h,
                    h.s.id(&name),
                    &args_of(&[slot_int(1), slot.clone(), slot_host_value(token)]),
                );
                assert_eq!(r.0, RETURNED, "{name}: {}", text(&r));
                let mut rd = Rd::new(&r.1);
                let got = H::unbox_map_json(&h.dec_slot(&mut rd, true));
                let want = match shape {
                    "" => s.clone(),
                    "_list" => json!([s, null, s]),
                    _ => json!({"k": s, "z": null}),
                };
                assert_eq!(got, want, "{name}");

                let r = sync_id(
                    &h,
                    h.s.id(&name),
                    &args_of(&[slot_omitted(), slot, slot_host_value(token + 1)]),
                );
                assert_eq!(r.0, REFUSED);
                assert!(token_reported(&h, token + 1));
                for ch in hs {
                    assert_eq!(h.release(ch), OK);
                }
                token += 2;
            }
        }
    }
}

#[test]
fn pinned_projections_are_their_reduced_type() {
    let (_g, h) = host();
    let string = json!({"kind": "string"});
    let take = h.func("take_psource");
    assert_eq!(take["returns"], string, "{take}");
    let give = h.func("give_pitem");
    assert_eq!(give["params"][1]["type"], string, "{give}");
    assert_eq!(give["returns"], string, "{give}");
    let ptext_tid = h.type_id("PText");
    let targs = format!(r#"[{{"kind": "class", "id": {ptext_tid}}}]"#);

    let (rc, id, entry) = instantiate(&h, "take_psource", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["returns"], string, "{entry}");
    let pt_h = h.alloc(ptext_tid, &args_of(&[slot_str("hello")]));
    let r = sync_id(&h, id, &args_of(&[slot_handle(pt_h)]));
    assert_eq!(r, (RETURNED, slot_str("hello")));
    assert_eq!(h.release(pt_h), OK);

    let (rc, id, entry) = instantiate(&h, "give_pitem", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["params"][1]["type"], string, "{entry}");
    assert_eq!(entry["returns"], string, "{entry}");
    let pt_h = h.alloc(ptext_tid, &args_of(&[slot_str("unused")]));
    let r = sync_id(&h, id, &args_of(&[slot_handle(pt_h), slot_str("item")]));
    assert_eq!(r, (RETURNED, slot_str("item")));
    assert_eq!(h.release(pt_h), OK);

    let open = h.func("take_open");
    assert_eq!(open["returns"]["kind"], "erased", "{open}");
    let (rc, id, entry) = instantiate(&h, "take_open", &targs);
    assert_eq!(rc, OK, "{entry}");
    let entry: Json = serde_json::from_str(&entry).unwrap();
    assert_eq!(entry["returns"], string, "{entry}");
    let pt_h = h.alloc(ptext_tid, &args_of(&[slot_str("open")]));
    let r = sync_id(&h, id, &args_of(&[slot_handle(pt_h)]));
    assert_eq!(r, (RETURNED, slot_str("open")));
    assert_eq!(h.release(pt_h), OK);
}

#[test]
fn union_member_numbers_do_not_depend_on_the_order_written() {
    let (_g, h) = host();
    let bool_string = json!({"kind": "union", "members": [{"kind": "bool"}, {"kind": "string"}]});
    let int_float = json!({"kind": "union", "members": [{"kind": "int"}, {"kind": "float"}]});
    for f in ["order_sb", "order_bs"] {
        assert_eq!(h.func(f)["params"][0]["type"], bool_string, "{f}");
        assert_eq!(h.func(f)["returns"], bool_string, "{f}");
        assert_eq!(
            h.sync(f, &args_of(&[slot_bool(true)])),
            (RETURNED, slot_bool(true)),
            "{f}"
        );
        assert_eq!(
            h.sync(f, &args_of(&[slot_str("s")])),
            (RETURNED, slot_str("s")),
            "{f}"
        );
    }
    for f in ["order_if", "order_fi"] {
        assert_eq!(h.func(f)["params"][0]["type"], int_float, "{f}");
        assert_eq!(h.func(f)["returns"], int_float, "{f}");
    }
    let string_a = json!({"kind": "union", "members": [
        {"kind": "string"}, {"kind": "literal", "value": "a"}]});
    assert_eq!(h.func("order_la")["returns"], string_a);
    assert_eq!(h.func("order_al")["returns"], string_a);
    assert_eq!(
        h.sync("order_la", &args_of(&[slot_str("a")])),
        (RETURNED, slot_str("a"))
    );
    assert_eq!(
        h.sync("order_al", &args_of(&[slot_str("a")])),
        (RETURNED, slot_str("a"))
    );
}

#[test]
fn one_object_crosses_as_one_handle() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 1));
    let arg = args_of(&[slot_handle(d)]);
    for i in 0..3u64 {
        let v = h.returned("tok_echo", h.sync("tok_echo", &arg));
        assert_eq!(handle_of(&v), d);
        assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2 + i));
    }
    let _ = h.sync("tok_cancelled", &arg);
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 4));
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
    assert_eq!(
        (handle_of(&v["fields"]["a"]), handle_of(&v["fields"]["b"])),
        (d, d)
    );
    let v = h.returned("tok_map", h.sync("tok_map", &arg));
    assert_eq!(
        (handle_of(&v["map"][0][1]), handle_of(&v["map"][1][1])),
        (d, d)
    );
    let v = h.returned("tok_or_int", h.sync("tok_or_int", &arg));
    assert_eq!(handle_of(&v), d, "{v}");
    let counts = base.1 + 4 + 2 + 2 + 2 + 1;
    assert_eq!(handle_stats(&h), (base.0 + 1, counts));
    for left in (1..counts - base.1).rev() {
        assert_eq!(h.release(d), OK);
        assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + left));
        assert_eq!(h.sync("tok_cancelled", &arg).0, RETURNED);
    }
    assert_eq!(h.release(d), OK);
    assert_eq!(handle_stats(&h), base);
    assert_eq!(h.release(d), UNKNOWN_HANDLE);
    assert_eq!(h.sync("tok_cancelled", &arg).0, REFUSED);
    let e = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    assert_ne!(e, d);
    assert_eq!(h.release(e), OK);
    let v = h.returned("fn_twice", h.sync("fn_twice", &no_args()));
    let fs: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(fs[0], fs[1], "{v}");
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2));
    assert_eq!(h.release(fs[0]), OK);
    assert_eq!(h.release(fs[1]), OK);
    assert_eq!(handle_stats(&h), base);
}

#[test]
fn class_handles_from_many_threads() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    std::thread::scope(|sc| {
        for t in 0..8 {
            let h = &h;
            sc.spawn(move || {
                for i in 0..200 {
                    let n = t * 1000 + i;
                    let name = format!("n{n}");
                    let p_h = h.alloc_person(&name, n, &["t"], "l", n, None);
                    let r = h.sync("echo_person", &args_of(&[slot_handle(p_h)]));
                    assert_eq!((r.0, read_ref_handle(&r.1).0), (RETURNED, p_h));
                    assert_eq!(
                        h.returned("echo_person", r),
                        person_json(&name, n, &["t"], "l", n, None)
                    );
                    assert_eq!(h.release(p_h), OK);
                }
            });
        }
    });
    assert_eq!(handle_stats(&h), base);
}

#[test]
fn one_handle_survives_collections_between_crossings() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    let arg = args_of(&[slot_handle(d)]);
    for i in 0..20 {
        let (st, bytes) = h.sync("chain", &args_of(&[slot_int(50 + i)]));
        assert_eq!(st, RETURNED);
        let (ch, _, _) = read_ref_handle(&bytes);
        assert_eq!(h.release(ch), OK);
        let v = h.returned("tok_echo", h.sync("tok_echo", &arg));
        assert_eq!(handle_of(&v), d, "after churn {i}");
    }
    for _ in 0..21 {
        assert_eq!(h.release(d), OK);
    }
    assert_eq!(handle_stats(&h), base);
}

#[test]
fn a_crossing_racing_a_release_keeps_its_id() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    for round in 0..50 {
        let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
        let arg = args_of(&[slot_handle(d)]);
        let (got, released) = std::thread::scope(|sc| {
            let t = sc.spawn(|| h.release(d));
            let r = h.sync("tok_echo", &arg);
            (r, t.join().unwrap())
        });
        assert_eq!(released, OK);
        if got.0 == RETURNED {
            let back = handle_of(&h.returned("tok_echo", got));
            assert_eq!(
                h.sync("tok_cancelled", &args_of(&[slot_handle(back)])).0,
                RETURNED
            );
            assert_eq!(h.release(back), OK);
        } else {
            assert_eq!(got.0, REFUSED, "{}", text(&got));
        }
        assert_eq!(handle_stats(&h), base, "round {round}");
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn one_handle_through_a_host_call() {
    let (_g, h) = host();
    let base = handle_stats(&h);
    let d = handle_of(&h.returned("tok", h.sync("tok", &no_args())));
    let args = args_of(&[slot_host_fn(79), slot_handle(d)]);
    let id = h.s.start_call("cb_tok", &args);
    let (ev, bytes) = h.next_event();
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 79));
    let (cb_h, cb_kind, _) = read_ref_handle(&bytes[4..]);
    assert_eq!((cb_h, cb_kind), (d, KIND_OBJECT));
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 2));
    let reply = slot_handle(d);
    let rc = unsafe { (h.s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) };
    assert_eq!(rc, OK);
    let (ev, bytes) = h.next_event();
    assert_eq!(
        (ev.kind, ev.call, ev.status),
        (EVENT_FINISHED, id, RETURNED)
    );
    let (ret_h, _, _) = read_ref_handle(&bytes);
    assert_eq!(ret_h, d, "the result is the same id");
    assert_eq!(handle_stats(&h), (base.0 + 1, base.1 + 3));
    for _ in 0..3 {
        assert_eq!(h.release(d), OK);
    }
    assert_eq!(handle_stats(&h), base);
}

#[test]
fn a_class_with_an_underscore_field_crosses_by_its_fields() {
    let (_g, h) = host();
    let sec_tid = h.type_id("Secret");
    let def = h.type_def(u64::from(sec_tid));
    assert_eq!(def["kind"], "class", "{def}");
    let names: Vec<&str> = def["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["name", "_token"]);
    let sec_h = h.alloc(sec_tid, &args_of(&[slot_str("ada"), slot_str("t0k")]));
    let v = h.returned(
        "echo_secret",
        h.sync("echo_secret", &args_of(&[slot_handle(sec_h)])),
    );
    assert_eq!(
        v,
        json!({"class": "Secret", "fields": {"name": "ada", "_token": "t0k"}})
    );
    assert_eq!(h.release(sec_h), OK);

    let d = h.returned("dur", h.sync("dur", &args_of(&[slot_int(1500)])));
    assert_eq!(
        d,
        json!({"class": "baml.time.Duration", "fields": {"_nanoseconds": {"neg": false, "mag": mag(1_500_000_000)}}})
    );
    let dur_tid = h.type_id("baml.time.Duration");
    let dur_h = h.alloc(
        dur_tid,
        &args_of(&[slot_bigint(false, &mag(1_500_000_000))]),
    );
    let ns = h.returned("dur_ns", h.sync("dur_ns", &args_of(&[slot_handle(dur_h)])));
    assert_eq!(ns, json!({"neg": false, "mag": mag(1_500_000_000)}));
    assert_eq!(h.release(dur_h), OK);

    let token = h.type_def(u64::from(h.type_id("baml.spawn.CancelToken")));
    assert_eq!(token["kind"], "opaque", "{token}");
}
