//! Bridge3 Format v7 (flat handles-only wire protocol) C ABI end-to-end & soundness tests.
//!
//! Exercises:
//! - S1–S10 core primitives over `baml_lib_*` Format v7 (zero composite values on the wire;
//!   `string`, `bytes`, and `bigint` cross inline in both directions)
//! - Flat container ops: `baml_lib_alloc`, `baml_lib_alloc_typed`, `field_*`, `list_*`, `map_*`, `tuple_*`
//! - H2: Weak handle downgrade/upgrade under STW GC + 1:1 identity dedup
//! - H3: `BAML_LIB_TOO_SMALL` staging via `baml_lib_take` with zero handle leaks
//!   and strictly-once execution on mutators (`list_pop`, `list_remove`, `map_delete`)
//! - H8: Runtime invariance rejection (`Box<string>` -> `Box<int>`, `List<string>` -> `int[]`,
//!   `List<Team>` -> `(Team | Person)[]`)
//! - H9: `field_get` / `field_set` `expected_type_id` validation
#![cfg(all(unix, not(target_env = "musl")))]
#![allow(
    clippy::unwrap_used,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::undocumented_unsafe_blocks,
    unsafe_code
)]

mod common;
mod tmpdirs;

use baml_type::{
    FunctionParamMode, RealizedTy,
    realized_wire::{WireHead, decode_realized_ty},
};
use common::{LibEvent, LibResult, Session};
use libloading::Symbol;
use serde_json::Value as Json;

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const EMPTY: i32 = 2;
const UNKNOWN_HANDLE: i32 = 5;
const HOST_CALL: i32 = 6;
const ERR_INVALID_ARGUMENT: i32 = -2;
const ERR_INTERNAL: i32 = -4;
const ERR_TYPE_MISMATCH: i32 = -5;
const ERR_INVALID_OPERATION: i32 = -9;

const TARGET_EXPORT: u32 = 0;
const TARGET_CALLABLE: u32 = 1;

const SLOT_NULL: u8 = 0;
const SLOT_INT: u8 = 2;
const SLOT_STRING: u8 = 4;
const SLOT_BIGINT: u8 = 6;
const SLOT_HANDLE: u8 = 9;
const SLOT_REF_HANDLE: u8 = 10;
const SLOT_HOST_FUNCTION: u8 = 11;
const SLOT_HOST_VALUE: u8 = 12;

const KIND_FUNCTION: u8 = 0;
const KIND_FUTURE: u8 = 1;
const KIND_OBJECT: u8 = 2;
const KIND_INSTANCE: u8 = 3;
const KIND_LIST: u8 = 4;
const KIND_MAP: u8 = 5;
const KIND_TUPLE: u8 = 6;

struct GuardedSession {
    // Field order matters: `session` drops (calling `baml_lib_shutdown`) before `_guard` unlocks.
    session: Session,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl std::ops::Deref for GuardedSession {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

fn init_session() -> GuardedSession {
    let guard = common::serial();
    common::use_fixture("bridge3.baml");
    GuardedSession {
        session: Session::start(),
        _guard: guard,
    }
}

fn type_id(d: &Json, name: &str) -> u32 {
    d["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("type `{name}` not in describe"))["id"]
        .as_u64()
        .unwrap() as u32
}

fn fn_id(d: &Json, name: &str) -> u64 {
    d["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("function `{name}` not in describe"))["id"]
        .as_u64()
        .unwrap()
}

fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_slot_null(buf: &mut Vec<u8>) {
    buf.push(SLOT_NULL);
}

fn put_slot_int(buf: &mut Vec<u8>, v: i64) {
    buf.push(SLOT_INT);
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_slot_str(buf: &mut Vec<u8>, s: &str) {
    buf.push(SLOT_STRING);
    put_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
}

fn put_slot_bigint(buf: &mut Vec<u8>, neg: bool, le_mag: &[u8]) {
    buf.push(SLOT_BIGINT);
    buf.push(u8::from(neg));
    put_u32(buf, le_mag.len() as u32);
    buf.extend_from_slice(le_mag);
}

fn read_slot_str(b: &[u8]) -> &str {
    assert_eq!(b[0], SLOT_STRING, "expected SLOT_STRING tag, got {b:?}");
    let len = read_u32(&b[1..5]) as usize;
    assert_eq!(b.len(), 5 + len);
    std::str::from_utf8(&b[5..]).unwrap()
}

fn put_slot_handle(buf: &mut Vec<u8>, h: u64) {
    buf.push(SLOT_HANDLE);
    buf.extend_from_slice(&h.to_le_bytes());
}

fn put_slot_host_fn(buf: &mut Vec<u8>, id: u64) {
    buf.push(SLOT_HOST_FUNCTION);
    buf.extend_from_slice(&id.to_le_bytes());
}

fn put_slot_host_value(buf: &mut Vec<u8>, token: u64) {
    buf.push(SLOT_HOST_VALUE);
    buf.extend_from_slice(&token.to_le_bytes());
}

fn read_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

fn read_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

fn read_ref_handle(b: &[u8]) -> (u64, u8, u32) {
    assert_eq!(
        b[0], SLOT_REF_HANDLE,
        "expected SLOT_REF_HANDLE tag, got {b:?}"
    );
    (read_u64(&b[1..9]), b[9], read_u32(&b[10..14]))
}

fn take_staged(_s: &Session, take_id: u64, needed: usize) -> Vec<u8> {
    let take: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_take").unwrap() };
    let mut buf = vec![0u8; needed];
    let mut got = 0usize;
    let rc = unsafe { take(take_id, buf.as_mut_ptr(), buf.len(), &raw mut got) };
    assert_eq!(rc, OK);
    assert_eq!(got, needed);
    buf
}

fn call_sync_flat(s: &Session, func: u64, args: &[u8]) -> (LibResult, Vec<u8>) {
    let call_sync: Symbol<
        '_,
        unsafe extern "C" fn(
            u32,
            u64,
            *const u8,
            usize,
            u64,
            *mut u8,
            usize,
            *mut LibResult,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_call_sync").unwrap() };
    let mut res = LibResult::default();
    let mut buf = vec![0u8; 256];
    let rc = unsafe {
        call_sync(
            TARGET_EXPORT,
            func,
            args.as_ptr(),
            args.len(),
            0,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut res,
        )
    };
    if rc == TOO_SMALL {
        let data = take_staged(s, res.call, res.len as usize);
        return (res, data);
    }
    assert_eq!(rc, OK, "call_sync failed rc={rc} res={res:?}");
    buf.truncate(res.len as usize);
    (res, buf)
}

fn empty_args() -> Vec<u8> {
    0u32.to_le_bytes().to_vec()
}

fn release(_s: &Session, h: u64) -> i32 {
    let f: Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_release").unwrap() };
    unsafe { f(h) }
}

fn stats_handles(_s: &Session) -> u64 {
    let f: Symbol<'_, unsafe extern "C" fn(*mut u8, usize) -> usize> =
        unsafe { common::lib().get(b"baml_lib_stats").unwrap() };
    let n = unsafe { f(std::ptr::null_mut(), 0) };
    let mut buf = vec![0u8; n];
    unsafe { f(buf.as_mut_ptr(), buf.len()) };
    let j: Json = serde_json::from_slice(&buf).unwrap();
    j["handles"].as_u64().unwrap()
}

fn last_error(_s: &Session) -> Json {
    let f: Symbol<'_, unsafe extern "C" fn(*mut u8, usize) -> usize> =
        unsafe { common::lib().get(b"baml_lib_last_error").unwrap() };
    let n = unsafe { f(std::ptr::null_mut(), 0) };
    if n == 0 {
        return Json::Null;
    }
    let mut buf = vec![0u8; n];
    unsafe { f(buf.as_mut_ptr(), buf.len()) };
    serde_json::from_slice(&buf).unwrap()
}

#[test]
fn bridge3_s1_s2_s3_s5_s6_s9_s10_and_soundness() {
    let s = init_session();
    assert_eq!(s.describe["format"], 7);
    assert!(
        s.describe["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str() == Some("handles"))
    );

    let team_tid = type_id(&s.describe, "Team");
    let person_tid = type_id(&s.describe, "Person");
    let invalid_age_tid = type_id(&s.describe, "InvalidAge");

    // Load C symbols
    let alloc: Symbol<'_, unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_alloc").unwrap() };
    let alloc_typed: Symbol<
        '_,
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_alloc_typed").unwrap() };
    let field_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_field_get").unwrap() };
    let field_set: Symbol<'_, unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_field_set").unwrap() };
    let repr: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_repr").unwrap() };
    let handle_kind: Symbol<'_, unsafe extern "C" fn(u64, *mut u8) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_kind").unwrap() };
    let handle_type_id: Symbol<'_, unsafe extern "C" fn(u64, *mut u32) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_type_id").unwrap() };
    let handle_same: Symbol<'_, unsafe extern "C" fn(u64, u64, *mut u8) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_same").unwrap() };
    let handle_retain: Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_retain").unwrap() };
    let handle_downgrade: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_downgrade").unwrap() };
    let handle_upgrade: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_upgrade").unwrap() };
    let handle_weak_release: Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_weak_release").unwrap() };

    // ------------------------------------------------------------------------
    // 1. S1 & S2: Allocate Team & Person via flat slot arrays, pass handle to
    //    rename_team, verify live mutation + 1:1 identity + instance_fields + H9
    // ------------------------------------------------------------------------
    let str_list_json = br#"{"kind":"list","of":{"kind":"string"}}"#;
    let mut tags_payload = Vec::new();
    put_u32(&mut tags_payload, 1);
    put_slot_str(&mut tags_payload, "bridge");
    let mut tags_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                tags_payload.as_ptr(),
                tags_payload.len(),
                &raw mut tags_h,
            )
        },
        OK
    );

    let mut team_payload = Vec::new();
    put_u32(&mut team_payload, 3);
    put_slot_str(&mut team_payload, "Core");
    put_slot_handle(&mut team_payload, tags_h);
    put_slot_null(&mut team_payload);

    let mut team_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                team_tid,
                team_payload.as_ptr(),
                team_payload.len(),
                &raw mut team_h,
            )
        },
        OK
    );
    assert_eq!(release(&s, tags_h), OK);

    let mut kind = 0u8;
    let mut tid = 0u32;
    assert_eq!(unsafe { handle_kind(team_h, &raw mut kind) }, OK);
    assert_eq!(kind, KIND_INSTANCE);
    assert_eq!(unsafe { handle_type_id(team_h, &raw mut tid) }, OK);
    assert_eq!(tid, team_tid);

    // H9: field_get with wrong expected_type_id -> ERR_TYPE_MISMATCH
    let mut out = [0u8; 256];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    assert_eq!(
        unsafe {
            field_get(
                team_h,
                person_tid,
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_TYPE_MISMATCH
    );
    assert_eq!(last_error(&s)["kind"], "type_mismatch");

    // Allocate Person mixing inline string/int with live `team_h` handle
    let mut person_payload = Vec::new();
    put_u32(&mut person_payload, 3);
    put_slot_str(&mut person_payload, "Ada");
    put_slot_int(&mut person_payload, 36);
    put_slot_handle(&mut person_payload, team_h);

    let mut ada_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                person_tid,
                person_payload.as_ptr(),
                person_payload.len(),
                &raw mut ada_h,
            )
        },
        OK
    );

    // Call rename_team(ada_h, "Bridge3") with flat slots
    let mut args = Vec::new();
    put_u32(&mut args, 2);
    put_slot_handle(&mut args, ada_h);
    put_slot_str(&mut args, "Bridge3");
    let (res, ret_bytes) = call_sync_flat(&s, fn_id(&s.describe, "rename_team"), &args);
    assert_eq!(res.status, common::RETURNED);
    let (returned_team_h, ret_kind, ret_tid) = read_ref_handle(&ret_bytes);
    assert_eq!(ret_kind, KIND_INSTANCE);
    assert_eq!(ret_tid, team_tid);
    assert_eq!(returned_team_h, team_h, "1:1 heap identity via by_addr!");
    let mut same = 0u8;
    assert_eq!(
        unsafe { handle_same(returned_team_h, team_h, &raw mut same) },
        OK
    );
    assert_eq!(same, 1);

    // Read team.name as inline SLOT_STRING
    assert_eq!(
        unsafe {
            field_get(
                team_h,
                team_tid,
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_slot_str(&out[..out_len]), "Bridge3");

    // Mutate ada.age via field_set (flat SLOT_INT), verify live
    let mut age_slot = Vec::new();
    put_slot_int(&mut age_slot, 42);
    assert_eq!(
        unsafe { field_set(ada_h, person_tid, 1, age_slot.as_ptr(), age_slot.len()) },
        OK
    );
    assert_eq!(
        unsafe {
            field_get(
                ada_h,
                person_tid,
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(out[0], SLOT_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 42);

    assert_eq!(release(&s, returned_team_h), OK);
    assert_eq!(release(&s, ada_h), OK);
    assert_eq!(release(&s, team_h), OK);
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 2. H3: TOO_SMALL staging via baml_lib_take on list_pop / map_delete
    // ------------------------------------------------------------------------
    let (res, reg_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_registry"), &empty_args());
    assert_eq!(res.status, common::RETURNED);
    let (reg_h, _, _) = read_ref_handle(&reg_bytes);
    let reg_tid = type_id(&s.describe, "Registry");

    assert_eq!(
        unsafe {
            field_get(
                reg_h,
                reg_tid,
                0,
                std::ptr::null_mut(),
                0,
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        TOO_SMALL
    );
    assert_ne!(take_id, 0);
    let ordered_bytes = take_staged(&s, take_id, out_len);
    let (ordered_h, ordered_kind, _) = read_ref_handle(&ordered_bytes);
    assert_eq!(ordered_kind, KIND_LIST);

    assert_eq!(
        unsafe {
            field_get(
                reg_h,
                reg_tid,
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    let (by_slug_h, map_kind, _) = read_ref_handle(&out[..out_len]);
    assert_eq!(map_kind, KIND_MAP);

    let map_has: Symbol<'_, unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32> =
        unsafe { common::lib().get(b"baml_lib_map_has").unwrap() };
    let map_get: Symbol<
        '_,
        unsafe extern "C" fn(
            u64,
            *const u8,
            usize,
            *mut u8,
            *mut u8,
            usize,
            *mut usize,
            *mut u64,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_map_get").unwrap() };
    let map_delete: Symbol<
        '_,
        unsafe extern "C" fn(
            u64,
            *const u8,
            usize,
            *mut u8,
            *mut u8,
            usize,
            *mut usize,
            *mut u64,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_map_delete").unwrap() };
    let list_pop: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_list_pop").unwrap() };

    let mut key_dep = Vec::new();
    put_slot_str(&mut key_dep, "deprecated");
    let mut present = 0u8;
    assert_eq!(
        unsafe { map_has(by_slug_h, key_dep.as_ptr(), key_dep.len(), &raw mut present) },
        OK
    );
    assert_eq!(present, 1);
    assert_eq!(
        unsafe {
            map_get(
                by_slug_h,
                key_dep.as_ptr(),
                key_dep.len(),
                &raw mut present,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(present, 1);
    assert_eq!(&out[..out_len], &[SLOT_NULL]);

    let mut key_miss = Vec::new();
    put_slot_str(&mut key_miss, "missing");
    assert_eq!(
        unsafe {
            map_get(
                by_slug_h,
                key_miss.as_ptr(),
                key_miss.len(),
                &raw mut present,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(present, 0);

    // H3: list_pop with 0-byte buffer -> TOO_SMALL -> baml_lib_take -> strictly once!
    assert_eq!(
        unsafe {
            list_pop(
                ordered_h,
                std::ptr::null_mut(),
                0,
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        TOO_SMALL
    );
    let popped_bytes = take_staged(&s, take_id, out_len);
    let (popped_h, popped_kind, popped_tid) = read_ref_handle(&popped_bytes);
    assert_eq!(popped_kind, KIND_INSTANCE);
    assert_eq!(popped_tid, team_tid);
    assert_eq!(
        unsafe {
            list_pop(
                ordered_h,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        EMPTY
    );

    let mut key_core = Vec::new();
    put_slot_str(&mut key_core, "core");
    assert_eq!(
        unsafe {
            map_delete(
                by_slug_h,
                key_core.as_ptr(),
                key_core.len(),
                &raw mut present,
                std::ptr::null_mut(),
                0,
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        TOO_SMALL
    );
    assert_eq!(present, 1);
    let deleted_bytes = take_staged(&s, take_id, out_len);
    let (deleted_h, _, _) = read_ref_handle(&deleted_bytes);
    assert_eq!(deleted_h, popped_h, "aliased across list and map!");

    assert_eq!(release(&s, deleted_h), OK);
    assert_eq!(release(&s, popped_h), OK);
    assert_eq!(release(&s, by_slug_h), OK);
    assert_eq!(release(&s, ordered_h), OK);
    assert_eq!(release(&s, reg_h), OK);
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 3. S5: Cycles -> cycle-safe repr + field_get returns self handle
    // ------------------------------------------------------------------------
    let (res, cyc_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_cycle"), &empty_args());
    assert_eq!(res.status, common::RETURNED);
    let (cyc_h, _, _) = read_ref_handle(&cyc_bytes);
    assert_eq!(
        unsafe {
            repr(
                cyc_h,
                std::ptr::null_mut(),
                0,
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        TOO_SMALL
    );
    let repr_str = String::from_utf8(take_staged(&s, take_id, out_len)).unwrap();
    assert!(
        repr_str.contains("Team") && repr_str.contains("<cycle>"),
        "repr={repr_str}"
    );
    // Reading parent field returns the exact same handle id (enabling SDK-side cycle detection!)
    assert_eq!(
        unsafe {
            field_get(
                cyc_h,
                team_tid,
                2,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    let (parent_h, _, _) = read_ref_handle(&out[..out_len]);
    assert_ne!(parent_h, cyc_h);
    assert_eq!(
        unsafe {
            field_get(
                parent_h,
                team_tid,
                2,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    let (grandparent_h, _, _) = read_ref_handle(&out[..out_len]);
    assert_eq!(grandparent_h, cyc_h);
    assert_eq!(release(&s, grandparent_h), OK);
    assert_eq!(release(&s, parent_h), OK);
    assert_eq!(release(&s, cyc_h), OK);
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 4. H2 & S6: Weak handle downgrade/upgrade under GC + 1:1 identity dedup
    // ------------------------------------------------------------------------
    let empty_list_payload = 0u32.to_le_bytes();
    let mut t_tags_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                empty_list_payload.as_ptr(),
                empty_list_payload.len(),
                &raw mut t_tags_h,
            )
        },
        OK
    );
    let mut t_payload = Vec::new();
    put_u32(&mut t_payload, 3);
    put_slot_str(&mut t_payload, "Weak");
    put_slot_handle(&mut t_payload, t_tags_h);
    put_slot_null(&mut t_payload);
    let mut t_h = 0u64;
    assert_eq!(
        unsafe { alloc(team_tid, t_payload.as_ptr(), t_payload.len(), &raw mut t_h) },
        OK
    );
    assert_eq!(release(&s, t_tags_h), OK);

    let mut weak_h = 0u64;
    assert_eq!(unsafe { handle_downgrade(t_h, &raw mut weak_h) }, OK);
    assert_ne!(weak_h & (1u64 << 63), 0);

    let mut upgraded_h = 0u64;
    assert_eq!(unsafe { handle_upgrade(weak_h, &raw mut upgraded_h) }, OK);
    assert_eq!(upgraded_h, t_h, "H2: upgrade must deduplicate via by_addr!");

    assert_eq!(unsafe { handle_retain(t_h) }, OK);
    assert_eq!(release(&s, upgraded_h), OK);
    assert_eq!(release(&s, t_h), OK);
    assert_eq!(release(&s, t_h), OK);
    assert_eq!(release(&s, t_h), UNKNOWN_HANDLE);

    let (res, _) = call_sync_flat(&s, fn_id(&s.describe, "force_gc"), &empty_args());
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(
        unsafe { handle_upgrade(weak_h, &raw mut upgraded_h) },
        EMPTY
    );
    assert_eq!(unsafe { handle_weak_release(weak_h) }, OK);
    assert_eq!(
        unsafe { handle_upgrade(weak_h, &raw mut upgraded_h) },
        UNKNOWN_HANDLE
    );
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 5. H8: Runtime invariance rejection
    // ------------------------------------------------------------------------
    let int_json = br#"{"kind":"int"}"#;
    let mut bad_h = 0u64;
    let mut int_slot = Vec::new();
    put_slot_int(&mut int_slot, 42);
    assert_eq!(
        unsafe {
            alloc_typed(
                int_json.as_ptr(),
                int_json.len(),
                int_slot.as_ptr(),
                int_slot.len(),
                &raw mut bad_h,
            )
        },
        ERR_INVALID_OPERATION
    );

    let mut box_args = Vec::new();
    put_u32(&mut box_args, 1);
    put_slot_str(&mut box_args, "hello");
    let (res, str_box_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_str_box"), &box_args);
    assert_eq!(res.status, common::RETURNED);
    let (str_box_h, _, _) = read_ref_handle(&str_box_bytes);
    let mut bad_box_call = Vec::new();
    put_u32(&mut bad_box_call, 1);
    put_slot_handle(&mut bad_box_call, str_box_h);
    let (res, _) = call_sync_flat(&s, fn_id(&s.describe, "take_int_box"), &bad_box_call);
    assert_eq!(res.status, 6, "H8: Box<string> must not pass as Box<int>");
    assert_eq!(release(&s, str_box_h), OK);

    let mut str_list_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                empty_list_payload.as_ptr(),
                empty_list_payload.len(),
                &raw mut str_list_h,
            )
        },
        OK
    );
    let mut bad_list_call = Vec::new();
    put_u32(&mut bad_list_call, 1);
    put_slot_handle(&mut bad_list_call, str_list_h);
    let (res, _) = call_sync_flat(&s, fn_id(&s.describe, "take_int_list"), &bad_list_call);
    assert_eq!(res.status, 6, "H8: string[] must not pass as int[]");
    assert_eq!(release(&s, str_list_h), OK);

    let team_list_json =
        format!(r#"{{"kind":"list","of":{{"kind":"class","id":{team_tid},"name":"Team"}}}}"#);
    let mut team_list_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                team_list_json.as_ptr(),
                team_list_json.len(),
                empty_list_payload.as_ptr(),
                empty_list_payload.len(),
                &raw mut team_list_h,
            )
        },
        OK
    );
    let mut bad_union_list = Vec::new();
    put_u32(&mut bad_union_list, 1);
    put_slot_handle(&mut bad_union_list, team_list_h);
    let (res, _) = call_sync_flat(&s, fn_id(&s.describe, "take_union_list"), &bad_union_list);
    assert_eq!(
        res.status, 6,
        "H8: Team[] must not pass covariantly as (Team | Person)[]"
    );
    assert_eq!(release(&s, team_list_h), OK);

    // ------------------------------------------------------------------------
    // 6. Inline BigInt round-trip + Tuple handle (`tuple_get`)
    // ------------------------------------------------------------------------
    let tuple_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_tuple_get").unwrap() };

    let mag = 123_456_789_012_345_678u64.to_le_bytes();
    let mut bi_args = Vec::new();
    put_u32(&mut bi_args, 1);
    put_slot_bigint(&mut bi_args, true, &mag);
    let (res, bi_ret) = call_sync_flat(&s, fn_id(&s.describe, "echo_bigint"), &bi_args);
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(bi_ret[0], SLOT_BIGINT);
    assert_eq!(bi_ret[1], 1);
    assert_eq!(read_u32(&bi_ret[2..6]) as usize, mag.len());
    assert_eq!(&bi_ret[6..], &mag);

    // Tuple handle + tuple_get (string element returned inline as SLOT_STRING)
    let mut tup_args = Vec::new();
    put_u32(&mut tup_args, 2);
    put_slot_str(&mut tup_args, "hi");
    put_slot_int(&mut tup_args, 77);
    let (res, tup_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_tuple"), &tup_args);
    assert_eq!(res.status, common::RETURNED);
    let (tup_h, tup_kind, _) = read_ref_handle(&tup_ret);
    assert_eq!(tup_kind, KIND_TUPLE);
    assert_eq!(
        unsafe {
            tuple_get(
                tup_h,
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_slot_str(&out[..out_len]), "hi");
    assert_eq!(
        unsafe {
            tuple_get(
                tup_h,
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(out[0], SLOT_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 77);
    assert_eq!(release(&s, tup_h), OK);

    // ------------------------------------------------------------------------
    // 7. S10: Thrown BAML class returns as SLOT_REF_HANDLE
    // ------------------------------------------------------------------------
    let mut t2_tags_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                empty_list_payload.as_ptr(),
                empty_list_payload.len(),
                &raw mut t2_tags_h,
            )
        },
        OK
    );
    let mut t2_payload = Vec::new();
    put_u32(&mut t2_payload, 3);
    put_slot_str(&mut t2_payload, "T2");
    put_slot_handle(&mut t2_payload, t2_tags_h);
    put_slot_null(&mut t2_payload);
    let mut t2_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                team_tid,
                t2_payload.as_ptr(),
                t2_payload.len(),
                &raw mut t2_h,
            )
        },
        OK
    );
    assert_eq!(release(&s, t2_tags_h), OK);

    let mut p_payload = Vec::new();
    put_u32(&mut p_payload, 3);
    put_slot_str(&mut p_payload, "Young");
    put_slot_int(&mut p_payload, 30);
    put_slot_handle(&mut p_payload, t2_h);
    let mut p_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                person_tid,
                p_payload.as_ptr(),
                p_payload.len(),
                &raw mut p_h,
            )
        },
        OK
    );
    assert_eq!(release(&s, t2_h), OK);

    let mut throw_args = Vec::new();
    put_u32(&mut throw_args, 2);
    put_slot_handle(&mut throw_args, p_h);
    put_slot_int(&mut throw_args, 12);
    let (res, thrown_bytes) = call_sync_flat(&s, fn_id(&s.describe, "set_adult_age"), &throw_args);
    assert_eq!(res.status, common::THREW);
    let (err_h, err_kind, err_tid) = read_ref_handle(&thrown_bytes);
    assert_eq!(err_kind, KIND_INSTANCE);
    assert_eq!(err_tid, invalid_age_tid);
    assert_eq!(
        unsafe {
            field_get(
                err_h,
                invalid_age_tid,
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(out[0], SLOT_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 12);
    assert_eq!(release(&s, err_h), OK);
    assert_eq!(release(&s, p_h), OK);

    // ------------------------------------------------------------------------
    // 8. S7: Host callback receives flat REF_HANDLE args & live mutations work
    // ------------------------------------------------------------------------
    let prog_tid = type_id(&s.describe, "Progress");
    let mut prog_payload = Vec::new();
    put_u32(&mut prog_payload, 2);
    put_slot_int(&mut prog_payload, 0);
    put_slot_str(&mut prog_payload, "init");
    let mut prog_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                prog_tid,
                prog_payload.as_ptr(),
                prog_payload.len(),
                &raw mut prog_h,
            )
        },
        OK
    );

    let call_sync: Symbol<
        '_,
        unsafe extern "C" fn(
            u32,
            u64,
            *const u8,
            usize,
            u64,
            *mut u8,
            usize,
            *mut LibResult,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_call_sync").unwrap() };
    let reply_sync: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut LibResult) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_reply_sync").unwrap() };

    let mut pipe_args = Vec::new();
    put_u32(&mut pipe_args, 2);
    put_slot_handle(&mut pipe_args, prog_h);
    put_slot_host_fn(&mut pipe_args, 999);

    let mut res = LibResult::default();
    let mut buf = vec![0u8; 256];
    let mut rc = unsafe {
        call_sync(
            TARGET_EXPORT,
            fn_id(&s.describe, "run_pipeline"),
            pipe_args.as_ptr(),
            pipe_args.len(),
            0,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut res,
        )
    };
    let mut callbacks = 0;
    while rc == HOST_CALL {
        callbacks += 1;
        let argc = read_u32(&buf[..4]);
        assert_eq!(argc, 1);
        let (cb_prog_h, cb_kind, cb_tid) = read_ref_handle(&buf[4..res.len as usize]);
        assert_eq!(cb_kind, KIND_INSTANCE);
        assert_eq!(cb_tid, prog_tid);
        assert_eq!(
            cb_prog_h, prog_h,
            "S7: callback receives exact same handle!"
        );
        if callbacks == 1 {
            let mut new_lbl = Vec::new();
            put_slot_str(&mut new_lbl, "annotated-by-host");
            assert_eq!(
                unsafe { field_set(cb_prog_h, prog_tid, 1, new_lbl.as_ptr(), new_lbl.len()) },
                OK
            );
        }
        assert_eq!(release(&s, cb_prog_h), OK);
        let reply_null = [SLOT_NULL];
        rc = unsafe {
            reply_sync(
                res.reply,
                0,
                reply_null.as_ptr(),
                reply_null.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut res,
            )
        };
    }
    assert_eq!(rc, OK);
    assert_eq!(callbacks, 2);
    assert_eq!(read_slot_str(&buf[..res.len as usize]), "annotated-by-host");
    assert_eq!(release(&s, prog_h), OK);

    // ------------------------------------------------------------------------
    // 9. S8: BAML closure + FutureRef await via baml_lib_future_await!
    // ------------------------------------------------------------------------
    let counter_tid = type_id(&s.describe, "Counter");
    let mut cnt_payload = Vec::new();
    put_u32(&mut cnt_payload, 1);
    put_slot_int(&mut cnt_payload, 10);
    let mut cnt_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                counter_tid,
                cnt_payload.as_ptr(),
                cnt_payload.len(),
                &raw mut cnt_h,
            )
        },
        OK
    );
    let mut inc_args = Vec::new();
    put_u32(&mut inc_args, 1);
    put_slot_handle(&mut inc_args, cnt_h);
    let (res, fn_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_incrementer"), &inc_args);
    assert_eq!(res.status, common::RETURNED);
    let (fn_h, fn_kind, _) = read_ref_handle(&fn_ret);
    assert_eq!(fn_kind, KIND_FUNCTION);

    let mut clo_args = Vec::new();
    put_u32(&mut clo_args, 1);
    put_slot_int(&mut clo_args, 5);
    let mut clo_res = LibResult::default();
    let rc = unsafe {
        call_sync(
            TARGET_CALLABLE,
            fn_h,
            clo_args.as_ptr(),
            clo_args.len(),
            0,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut clo_res,
        )
    };
    assert_eq!(rc, OK);
    assert_eq!(buf[0], SLOT_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 15);
    assert_eq!(release(&s, fn_h), OK);
    assert_eq!(release(&s, cnt_h), OK);

    // S8: spawn_team -> FutureRef -> baml_lib_future_await -> TeamRef!
    let mut spawn_args = Vec::new();
    put_u32(&mut spawn_args, 1);
    put_slot_str(&mut spawn_args, "AsyncTeam");
    let (res, fut_ret) = call_sync_flat(&s, fn_id(&s.describe, "spawn_team"), &spawn_args);
    assert_eq!(res.status, common::RETURNED);
    let (fut_h, fut_kind, _) = read_ref_handle(&fut_ret);
    assert_eq!(fut_kind, KIND_FUTURE);

    let future_await: Symbol<'_, unsafe extern "C" fn(u64, u32, u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_future_await").unwrap() };
    let next_event: Symbol<'_, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_next_event").unwrap() };

    let mut await_call = 0u64;
    assert_eq!(
        unsafe { future_await(fut_h, 0, 5000, &raw mut await_call) },
        OK
    );
    assert_ne!(await_call, 0);
    assert_eq!(release(&s, fut_h), OK);

    let mut ev = LibEvent::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let erc = unsafe { next_event(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
        if erc == OK && ev.kind == common::EVENT_FINISHED && ev.call == await_call {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for future_await event"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(ev.status, common::RETURNED);
    let (async_team_h, async_kind, async_tid) = read_ref_handle(&buf[..ev.len as usize]);
    assert_eq!(async_kind, KIND_INSTANCE);
    assert_eq!(async_tid, team_tid);
    assert_eq!(release(&s, async_team_h), OK);
    assert_eq!(stats_handles(&s), 0, "all handles cleaned up cleanly!");
}

fn fetch_handle_type(s: &Session, handle: u64) -> RealizedTy<WireHead> {
    let f: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_type").unwrap() };
    let mut buf = vec![0u8; 512];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    let rc = unsafe {
        f(
            handle,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    let bytes = if rc == TOO_SMALL {
        take_staged(s, take_id, out_len)
    } else {
        assert_eq!(rc, OK, "baml_lib_handle_type failed: rc={rc}");
        assert_eq!(take_id, 0);
        buf[..out_len].to_vec()
    };
    decode_realized_ty(&bytes).expect("valid RealizedTy from baml_lib_handle_type")
}

fn fetch_realized_type(s: &Session, rtid: u32) -> RealizedTy<WireHead> {
    let f: Symbol<'_, unsafe extern "C" fn(u32, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_realized_type").unwrap() };
    let mut buf = vec![0u8; 512];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    let rc = unsafe {
        f(
            rtid,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    let bytes = if rc == TOO_SMALL {
        take_staged(s, take_id, out_len)
    } else {
        assert_eq!(rc, OK, "baml_lib_realized_type({rtid}) failed: rc={rc}");
        assert_eq!(take_id, 0);
        buf[..out_len].to_vec()
    };
    decode_realized_ty(&bytes).expect("valid RealizedTy from baml_lib_realized_type")
}

#[test]
fn bridge3_realized_types_all_7_kinds_and_captured_handles_race() {
    let s = init_session();
    assert!(
        s.describe["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str() == Some("realized_type_pb")),
        "describe capabilities must advertise realized_type_pb"
    );

    let nominal_count = s.describe["types"].as_array().unwrap().len() as u32;
    let team_tid = type_id(&s.describe, "Team");
    let person_tid = type_id(&s.describe, "Person");
    let box_tid = type_id(&s.describe, "Box");
    let registry_tid = type_id(&s.describe, "Registry");
    let counter_tid = type_id(&s.describe, "Counter");
    let cancel_token_tid = type_id(&s.describe, "CancelToken");

    let handle_type_fn: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_handle_type").unwrap() };
    let realized_type_fn: Symbol<
        '_,
        unsafe extern "C" fn(u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_realized_type").unwrap() };
    let handle_downgrade: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_downgrade").unwrap() };
    let handle_weak_release: Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_handle_weak_release").unwrap() };
    let field_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_field_get").unwrap() };
    let alloc: Symbol<'_, unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_alloc").unwrap() };
    let alloc_typed: Symbol<
        '_,
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_alloc_typed").unwrap() };

    // ------------------------------------------------------------------------
    // 1. Error paths & Option A1 TOO_SMALL staging for handle_type & realized_type
    // ------------------------------------------------------------------------
    let mut small_buf = [0u8; 1];
    let mut out_len = 0usize;
    let mut take_id = 0u64;

    // Unknown realized_type_id (out of range AND uninstantiated generic template `Box`).
    assert_eq!(
        unsafe {
            realized_type_fn(
                999_999,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe {
            realized_type_fn(
                box_tid,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INVALID_ARGUMENT,
        "uninstantiated generic class template slot must return INVALID_ARGUMENT"
    );
    // Unknown handle -> UNKNOWN_HANDLE.
    assert_eq!(
        unsafe {
            handle_type_fn(
                0xdead_beef,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        UNKNOWN_HANDLE
    );

    // ------------------------------------------------------------------------
    // 2. Kind INSTANCE: non-generic `Team` (fast-path nominal ID) + TOO_SMALL staging
    //    + weak handle rejection + generic `Box<int>` vs `Box<string>`
    // ------------------------------------------------------------------------
    let (_, team_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_cycle"), &empty_args());
    let (team_h, team_kind, team_rtid) = read_ref_handle(&team_ret);
    assert_eq!(team_kind, KIND_INSTANCE);
    assert_eq!(
        team_rtid, team_tid,
        "non-generic class uses pre-populated nominal describe_type_id"
    );

    // Force TOO_SMALL -> baml_lib_take on BOTH baml_lib_handle_type and baml_lib_realized_type!
    let rc = unsafe {
        handle_type_fn(
            team_h,
            small_buf.as_mut_ptr(),
            1,
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    assert!(out_len > 1);
    assert_ne!(take_id, 0);
    let staged_ht = decode_realized_ty(&take_staged(&s, take_id, out_len)).unwrap();

    let rc = unsafe {
        realized_type_fn(
            team_rtid,
            small_buf.as_mut_ptr(),
            1,
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    assert!(out_len > 1);
    assert_ne!(take_id, 0);
    let staged_rt = decode_realized_ty(&take_staged(&s, take_id, out_len)).unwrap();
    assert_eq!(staged_ht, staged_rt);
    match &staged_ht {
        RealizedTy::Class(head, args) => {
            assert_eq!(head.describe_type_id, Some(team_tid));
            assert_eq!(head.qualified_name, "Team");
            assert!(args.is_empty());
        }
        other => panic!("expected Class(Team, []), got {other:?}"),
    }

    // Weak handle passed to baml_lib_handle_type -> UNKNOWN_HANDLE.
    let mut weak_h = 0u64;
    assert_eq!(unsafe { handle_downgrade(team_h, &raw mut weak_h) }, OK);
    assert_eq!(
        unsafe {
            handle_type_fn(
                weak_h,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        UNKNOWN_HANDLE
    );
    assert_eq!(unsafe { handle_weak_release(weak_h) }, OK);
    assert_eq!(release(&s, team_h), OK);
    // Stale handle -> UNKNOWN_HANDLE.
    assert_eq!(
        unsafe {
            handle_type_fn(
                team_h,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        UNKNOWN_HANDLE
    );

    // Generic `Box<int>` vs `Box<string>`
    let mut bi_args = Vec::new();
    put_u32(&mut bi_args, 1);
    put_slot_int(&mut bi_args, 42);
    let (_, box_int_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_int_box"), &bi_args);
    let (box_int_h, box_int_kind, box_int_rtid) = read_ref_handle(&box_int_ret);
    assert_eq!(box_int_kind, KIND_INSTANCE);
    assert!(box_int_rtid >= nominal_count);

    let mut bs_args = Vec::new();
    put_u32(&mut bs_args, 1);
    put_slot_str(&mut bs_args, "hello");
    let (_, box_str_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_str_box"), &bs_args);
    let (box_str_h, box_str_kind, box_str_rtid) = read_ref_handle(&box_str_ret);
    assert_eq!(box_str_kind, KIND_INSTANCE);
    assert!(box_str_rtid >= nominal_count);
    assert_ne!(
        box_int_rtid, box_str_rtid,
        "Box<int> and Box<string> must have distinct realized_type_ids"
    );

    let ty_bi = fetch_handle_type(&s, box_int_h);
    assert_eq!(ty_bi, fetch_realized_type(&s, box_int_rtid));
    match &ty_bi {
        RealizedTy::Class(head, args) => {
            assert_eq!(head.describe_type_id, Some(box_tid));
            assert_eq!(&**args, &[RealizedTy::Int]);
        }
        other => panic!("expected Box<int>, got {other:?}"),
    }
    let ty_bs = fetch_handle_type(&s, box_str_h);
    assert_eq!(ty_bs, fetch_realized_type(&s, box_str_rtid));
    match &ty_bs {
        RealizedTy::Class(head, args) => {
            assert_eq!(head.describe_type_id, Some(box_tid));
            assert_eq!(&**args, &[RealizedTy::String]);
        }
        other => panic!("expected Box<string>, got {other:?}"),
    }
    assert_eq!(release(&s, box_int_h), OK);
    assert_eq!(release(&s, box_str_h), OK);

    // ------------------------------------------------------------------------
    // 3. Kind OBJECT (opaque): `baml.spawn.CancelToken`
    // ------------------------------------------------------------------------
    let (_, tok_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_cancel_token"), &empty_args());
    let (tok_h, tok_kind, tok_rtid) = read_ref_handle(&tok_ret);
    assert_eq!(tok_kind, KIND_OBJECT);
    assert_eq!(tok_rtid, cancel_token_tid);
    let tok_ty = fetch_handle_type(&s, tok_h);
    assert_eq!(tok_ty, fetch_realized_type(&s, tok_rtid));
    match &tok_ty {
        RealizedTy::Class(head, args) => {
            assert_eq!(head.describe_type_id, Some(cancel_token_tid));
            assert_eq!(head.qualified_name, "baml.spawn.CancelToken");
            assert!(args.is_empty());
        }
        other => panic!("expected opaque Class(CancelToken), got {other:?}"),
    }
    assert_eq!(release(&s, tok_h), OK);

    // ------------------------------------------------------------------------
    // 4. Kind LIST: `int[]` vs `string[]`
    // ------------------------------------------------------------------------
    let (_, il_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_int_list"), &empty_args());
    let (il_h, il_kind, il_rtid) = read_ref_handle(&il_ret);
    assert_eq!(il_kind, KIND_LIST);
    assert!(il_rtid >= nominal_count);
    let (_, sl_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_str_list"), &empty_args());
    let (sl_h, sl_kind, sl_rtid) = read_ref_handle(&sl_ret);
    assert_eq!(sl_kind, KIND_LIST);
    assert!(sl_rtid >= nominal_count);
    assert_ne!(il_rtid, sl_rtid);
    assert_eq!(
        fetch_handle_type(&s, il_h),
        RealizedTy::List(Box::new(RealizedTy::Int))
    );
    assert_eq!(
        fetch_realized_type(&s, il_rtid),
        RealizedTy::List(Box::new(RealizedTy::Int))
    );
    assert_eq!(
        fetch_handle_type(&s, sl_h),
        RealizedTy::List(Box::new(RealizedTy::String))
    );
    assert_eq!(
        fetch_realized_type(&s, sl_rtid),
        RealizedTy::List(Box::new(RealizedTy::String))
    );
    assert_eq!(release(&s, il_h), OK);
    assert_eq!(release(&s, sl_h), OK);

    // ------------------------------------------------------------------------
    // 5. Kind MAP: `map<string, Team?>` from `make_registry().by_slug`
    // ------------------------------------------------------------------------
    let (_, reg_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_registry"), &empty_args());
    let (reg_h, reg_kind, reg_rtid) = read_ref_handle(&reg_ret);
    assert_eq!(reg_kind, KIND_INSTANCE);
    assert_eq!(reg_rtid, registry_tid);
    let mut out = [0u8; 256];
    assert_eq!(
        unsafe {
            field_get(
                reg_h,
                registry_tid,
                1,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    let (map_h, map_kind, map_rtid) = read_ref_handle(&out[..out_len]);
    assert_eq!(map_kind, KIND_MAP);
    assert!(map_rtid >= nominal_count);
    let map_ty = fetch_handle_type(&s, map_h);
    assert_eq!(map_ty, fetch_realized_type(&s, map_rtid));
    match &map_ty {
        RealizedTy::Map { key, value } => {
            assert_eq!(**key, RealizedTy::String);
            match &**value {
                RealizedTy::Union(ms) => {
                    assert_eq!(ms.len(), 2);
                    assert!(ms.iter().any(|m| matches!(m, RealizedTy::Null)));
                    assert!(ms.iter().any(|m| matches!(
                        m,
                        RealizedTy::Class(h, args) if h.describe_type_id == Some(team_tid) && args.is_empty()
                    )));
                }
                other => panic!("expected Team? union, got {other:?}"),
            }
        }
        other => panic!("expected Map<string, Team?>, got {other:?}"),
    }
    assert_eq!(release(&s, map_h), OK);
    assert_eq!(release(&s, reg_h), OK);

    // ------------------------------------------------------------------------
    // 6. Kind TUPLE: `(string, int)`
    // ------------------------------------------------------------------------
    let mut tup_args = Vec::new();
    put_u32(&mut tup_args, 2);
    put_slot_str(&mut tup_args, "abc");
    put_slot_int(&mut tup_args, 9);
    let (_, tup_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_tuple"), &tup_args);
    let (tup_h, tup_kind, tup_rtid) = read_ref_handle(&tup_ret);
    assert_eq!(tup_kind, KIND_TUPLE);
    assert!(tup_rtid >= nominal_count);
    let tup_ty = fetch_handle_type(&s, tup_h);
    assert_eq!(tup_ty, fetch_realized_type(&s, tup_rtid));
    assert_eq!(
        tup_ty,
        RealizedTy::Tuple(Box::new([RealizedTy::String, RealizedTy::Int]))
    );
    assert_eq!(release(&s, tup_h), OK);

    // ------------------------------------------------------------------------
    // 7. Kind FUNCTION: BAML closure, closure via `unknown` (now callable!),
    //    AND host closure with full `FunctionSignatureMeta`!
    // ------------------------------------------------------------------------
    let mut cnt_payload = Vec::new();
    put_u32(&mut cnt_payload, 1);
    put_slot_int(&mut cnt_payload, 0);
    let mut cnt_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                counter_tid,
                cnt_payload.as_ptr(),
                cnt_payload.len(),
                &raw mut cnt_h,
            )
        },
        OK
    );
    let mut inc_args = Vec::new();
    put_u32(&mut inc_args, 1);
    put_slot_handle(&mut inc_args, cnt_h);
    let (_, clo_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_incrementer"), &inc_args);
    let (clo_h, clo_kind, clo_rtid) = read_ref_handle(&clo_ret);
    assert_eq!(clo_kind, KIND_FUNCTION);
    assert!(clo_rtid >= nominal_count);
    let clo_ty = fetch_handle_type(&s, clo_h);
    assert_eq!(clo_ty, fetch_realized_type(&s, clo_rtid));
    match &clo_ty {
        RealizedTy::Function {
            params,
            ret,
            throws,
        } => {
            assert_eq!(params.len(), 1);
            assert_eq!(params[0].ty, RealizedTy::Int);
            assert_eq!(params[0].mode, FunctionParamMode::Required);
            assert_eq!(**ret, RealizedTy::Int);
            assert_eq!(**throws, RealizedTy::Never);
        }
        other => panic!("expected Function(int -> int throws never), got {other:?}"),
    }
    assert_eq!(release(&s, clo_h), OK);
    assert_eq!(release(&s, cnt_h), OK);

    // Closure returned through `unknown`: still has exact `RealizedTy::Function` AND is callable!
    let mut u_args = Vec::new();
    put_u32(&mut u_args, 1);
    put_slot_int(&mut u_args, 7);
    let (_, uclo_ret) = call_sync_flat(&s, fn_id(&s.describe, "make_unknown_closure"), &u_args);
    let (uclo_h, uclo_kind, uclo_rtid) = read_ref_handle(&uclo_ret);
    assert_eq!(uclo_kind, KIND_FUNCTION);
    assert!(uclo_rtid >= nominal_count);
    let uclo_ty = fetch_handle_type(&s, uclo_h);
    assert_eq!(uclo_ty, fetch_realized_type(&s, uclo_rtid));
    assert!(matches!(uclo_ty, RealizedTy::Function { .. }));

    let call_sync: Symbol<
        '_,
        unsafe extern "C" fn(
            u32,
            u64,
            *const u8,
            usize,
            u64,
            *mut u8,
            usize,
            *mut LibResult,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_call_sync").unwrap() };
    let mut call_u_args = Vec::new();
    put_u32(&mut call_u_args, 1);
    put_slot_int(&mut call_u_args, 35);
    let mut u_res = LibResult::default();
    let mut call_buf = [0u8; 64];
    let rc = unsafe {
        call_sync(
            TARGET_CALLABLE,
            uclo_h,
            call_u_args.as_ptr(),
            call_u_args.len(),
            0,
            call_buf.as_mut_ptr(),
            call_buf.len(),
            &raw mut u_res,
        )
    };
    assert_eq!(rc, OK);
    assert_eq!(u_res.status, common::RETURNED);
    assert_eq!(call_buf[0], SLOT_INT);
    assert_eq!(read_u64(&call_buf[1..9]) as i64, 42);
    assert_eq!(release(&s, uclo_h), OK);

    // Host closure echoed back from BAML -> carries exact `FunctionSignatureMeta`!
    let mut hf_args = Vec::new();
    put_u32(&mut hf_args, 1);
    put_slot_host_fn(&mut hf_args, 777);
    let (_, hf_ret) = call_sync_flat(&s, fn_id(&s.describe, "echo_host_fn"), &hf_args);
    let (hf_h, hf_kind, hf_rtid) = read_ref_handle(&hf_ret);
    assert_eq!(hf_kind, KIND_FUNCTION);
    assert!(hf_rtid >= nominal_count);
    let hf_ty = fetch_handle_type(&s, hf_h);
    assert_eq!(hf_ty, fetch_realized_type(&s, hf_rtid));
    match &hf_ty {
        RealizedTy::Function {
            params,
            ret,
            throws,
        } => {
            assert_eq!(params.len(), 1);
            assert_eq!(params[0].ty, RealizedTy::Int);
            assert_eq!(params[0].mode, FunctionParamMode::Required);
            assert_eq!(**ret, RealizedTy::String);
            assert_eq!(**throws, RealizedTy::Never);
        }
        other => {
            panic!("expected host closure Function(int -> string throws never), got {other:?}")
        }
    }
    assert_eq!(release(&s, hf_h), OK);

    // ------------------------------------------------------------------------
    // 8. Kind FUTURE: `Future<Team, never>`
    // ------------------------------------------------------------------------
    let mut sp_args = Vec::new();
    put_u32(&mut sp_args, 1);
    put_slot_str(&mut sp_args, "FutTeam");
    let (_, fut_ret) = call_sync_flat(&s, fn_id(&s.describe, "spawn_team"), &sp_args);
    let (fut_h, fut_kind, fut_rtid) = read_ref_handle(&fut_ret);
    assert_eq!(fut_kind, KIND_FUTURE);
    assert!(fut_rtid >= nominal_count);
    let fut_ty = fetch_handle_type(&s, fut_h);
    assert_eq!(fut_ty, fetch_realized_type(&s, fut_rtid));
    match &fut_ty {
        RealizedTy::Future(val_ty, err_ty) => {
            match &**val_ty {
                RealizedTy::Class(head, args) => {
                    assert_eq!(head.describe_type_id, Some(team_tid));
                    assert!(args.is_empty());
                }
                other => panic!("expected Future<Team, never>, got val {other:?}"),
            }
            assert_eq!(**err_ty, RealizedTy::Never);
        }
        other => panic!("expected Future, got {other:?}"),
    }
    assert_eq!(release(&s, fut_h), OK);

    // ------------------------------------------------------------------------
    // 9. Async submit-then-release race (`CapturedHandles`) + GC movement!
    // ------------------------------------------------------------------------
    let str_list_json = br#"{"kind":"list","of":{"kind":"string"}}"#;
    let empty_list_payload = 0u32.to_le_bytes();
    let mut tags_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                empty_list_payload.as_ptr(),
                empty_list_payload.len(),
                &raw mut tags_h,
            )
        },
        OK
    );
    let mut t_payload = Vec::new();
    put_u32(&mut t_payload, 3);
    put_slot_str(&mut t_payload, "BeforeRace");
    put_slot_handle(&mut t_payload, tags_h);
    put_slot_null(&mut t_payload);
    let mut t_h = 0u64;
    assert_eq!(
        unsafe { alloc(team_tid, t_payload.as_ptr(), t_payload.len(), &raw mut t_h) },
        OK
    );
    assert_eq!(release(&s, tags_h), OK);

    let mut p_payload = Vec::new();
    put_u32(&mut p_payload, 3);
    put_slot_str(&mut p_payload, "Racer");
    put_slot_int(&mut p_payload, 33);
    put_slot_handle(&mut p_payload, t_h);
    let mut p_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                person_tid,
                p_payload.as_ptr(),
                p_payload.len(),
                &raw mut p_h,
            )
        },
        OK
    );
    assert_eq!(release(&s, t_h), OK);

    let call_async: Symbol<'_, unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64> =
        unsafe { common::lib().get(b"baml_lib_call").unwrap() };
    let next_event: Symbol<'_, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_next_event").unwrap() };

    let mut race_args = Vec::new();
    put_u32(&mut race_args, 2);
    put_slot_handle(&mut race_args, p_h);
    put_slot_str(&mut race_args, "AfterRace");
    let race_call = unsafe {
        call_async(
            TARGET_EXPORT,
            fn_id(&s.describe, "sleep_and_rename"),
            race_args.as_ptr(),
            race_args.len(),
            5000,
        )
    };
    assert_ne!(race_call, 0);

    // Immediately release `p_h` and force GC BEFORE `sleep_and_rename` completes!
    assert_eq!(release(&s, p_h), OK);
    assert_eq!(release(&s, p_h), UNKNOWN_HANDLE);
    let _ = call_sync_flat(&s, fn_id(&s.describe, "force_gc"), &empty_args());

    // Any NEW call naming `p_h` must be refused immediately.
    let (late_res, _) = call_sync_flat(&s, fn_id(&s.describe, "rename_team"), &race_args);
    assert_eq!(late_res.status, common::REFUSED);

    // The already-submitted `race_call` MUST complete cleanly with "AfterRace"!
    let mut ev = LibEvent::default();
    let mut ev_buf = [0u8; 256];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let erc = unsafe { next_event(&raw mut ev, ev_buf.as_mut_ptr(), ev_buf.len()) };
        if erc == OK && ev.kind == common::EVENT_FINISHED && ev.call == race_call {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for sleep_and_rename event"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(ev.status, common::RETURNED);
    assert_eq!(read_slot_str(&ev_buf[..ev.len as usize]), "AfterRace");
    assert_eq!(stats_handles(&s), 0, "zero leaked handles after race test");
}

#[test]
fn bridge3_failed_alloc_and_list_set_do_not_drop_live_host_value() {
    let s = init_session();
    let hv_pair_tid = type_id(&s.describe, "HostValuePair");

    let alloc: Symbol<'_, unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_alloc").unwrap() };
    let alloc_typed: Symbol<
        '_,
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_alloc_typed").unwrap() };
    let list_set: Symbol<'_, unsafe extern "C" fn(u64, u64, *const u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_list_set").unwrap() };
    let next_event: Symbol<'_, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_next_event").unwrap() };

    let drain_host_value_drops = |target_token: u64| -> usize {
        let mut drops = 0usize;
        let mut ev = LibEvent::default();
        let mut ev_buf = [0u8; 256];
        loop {
            let rc = unsafe { next_event(&raw mut ev, ev_buf.as_mut_ptr(), ev_buf.len()) };
            if rc != OK {
                break;
            }
            if ev.kind == common::EVENT_HOST_VALUE_DROPPED && ev.host_fn == target_token {
                drops += 1;
            }
        }
        drops
    };

    let token = 7777u64;

    // 1. Allocate a live HostValuePair holding `token` (simulates host count = 1).
    let mut good_pair = Vec::new();
    put_u32(&mut good_pair, 2);
    put_slot_host_value(&mut good_pair, token);
    put_slot_int(&mut good_pair, 1);
    let mut live_pair_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                hv_pair_tid,
                good_pair.as_ptr(),
                good_pair.len(),
                &raw mut live_pair_h,
            )
        },
        OK
    );

    // 2. Allocate a live List<baml.host.Value> holding `token` (simulates host count = 2).
    let hv_list_json = br#"{"kind":"list","of":{"kind":"host_value"}}"#;
    let mut good_list = Vec::new();
    put_u32(&mut good_list, 1);
    put_slot_host_value(&mut good_list, token);
    let mut live_list_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                hv_list_json.as_ptr(),
                hv_list_json.len(),
                good_list.as_ptr(),
                good_list.len(),
                &raw mut live_list_h,
            )
        },
        OK
    );

    // 3. Failed `baml_lib_alloc`: field 0 decodes `token`, field 1 fails type check!
    // Host will synchronously roll back its own count; BAML must NOT emit any drop.
    let mut bad_pair = Vec::new();
    put_u32(&mut bad_pair, 2);
    put_slot_host_value(&mut bad_pair, token);
    put_slot_str(&mut bad_pair, "not-an-int");
    let mut bad_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                hv_pair_tid,
                bad_pair.as_ptr(),
                bad_pair.len(),
                &raw mut bad_h,
            )
        },
        ERR_TYPE_MISMATCH
    );
    assert_eq!(bad_h, 0);

    // 4. Failed `baml_lib_list_set`: slot decodes `token`, then index 999 is out of bounds!
    let mut hv_slot = Vec::new();
    put_slot_host_value(&mut hv_slot, token);
    assert_ne!(
        unsafe { list_set(live_list_h, 999, hv_slot.as_ptr(), hv_slot.len()) },
        OK
    );

    // Trigger several GC cycles so any unreachable HostValueObject created by
    // the failed ops gets collected. Zero drop notifications must fire!
    for _ in 0..3 {
        let _ = call_sync_flat(&s, fn_id(&s.describe, "force_gc"), &empty_args());
    }
    assert_eq!(
        drain_host_value_drops(token),
        0,
        "failed alloc and failed list_set must emit zero HOST_VALUE_DROPPED events after GC"
    );

    // 5. Release both live containers and GC -> exactly 2 drop events (one per live container).
    assert_eq!(release(&s, live_pair_h), OK);
    assert_eq!(release(&s, live_list_h), OK);
    let mut total_drops = 0usize;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while total_drops < 2 && std::time::Instant::now() < deadline {
        let _ = call_sync_flat(&s, fn_id(&s.describe, "force_gc"), &empty_args());
        total_drops += drain_host_value_drops(token);
        if total_drops < 2 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    assert_eq!(
        total_drops, 2,
        "expected exactly 2 HOST_VALUE_DROPPED events for the 2 live containers"
    );
    assert_eq!(stats_handles(&s), 0);
}

#[test]
fn bridge3_rejected_and_discarded_host_calls_release_encoded_handles() {
    let s = init_session();
    let call_sync: Symbol<
        '_,
        unsafe extern "C" fn(
            u32,
            u64,
            *const u8,
            usize,
            u64,
            *mut u8,
            usize,
            *mut LibResult,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_call_sync").unwrap() };
    let reply_sync: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut LibResult) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_reply_sync").unwrap() };

    let mut args = Vec::new();
    put_u32(&mut args, 1);
    put_slot_host_fn(&mut args, 8801);

    // Call `two_host_calls_with_team` with a short deadline so one spawned task
    // delivers a HOST_CALL carrying a `Team` REF_HANDLE and the second task's
    // host call is rejected by `post_host_call` or discarded by `next_host_call`
    // after the deadline fires.
    let mut res = LibResult::default();
    let mut buf = vec![0u8; 256];
    let rc = unsafe {
        call_sync(
            TARGET_EXPORT,
            fn_id(&s.describe, "two_host_calls_with_team"),
            args.as_ptr(),
            args.len(),
            200,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut res,
        )
    };
    assert_eq!(rc, HOST_CALL, "expected first HOST_CALL, got rc={rc}");
    let out = &buf[..res.len as usize];
    assert_eq!(read_u32(&out[..4]), 1);
    let (team_h, kind, _) = read_ref_handle(&out[4..]);
    assert_eq!(kind, KIND_INSTANCE);
    // Release the single handle that WAS delivered to the host.
    assert_eq!(release(&s, team_h), OK);

    // Wait past the 200ms deadline so the second host call is rejected/discarded.
    std::thread::sleep(std::time::Duration::from_millis(350));

    let mut reply_val = Vec::new();
    put_slot_int(&mut reply_val, 1);
    let mut res2 = LibResult::default();
    let rc2 = unsafe {
        reply_sync(
            res.reply,
            0,
            reply_val.as_ptr(),
            reply_val.len(),
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut res2,
        )
    };
    assert_eq!(rc2, OK);
    assert_eq!(res2.status, common::TIMED_OUT);

    // Wait briefly for spawned tasks to finish unwinding, then assert ZERO leaked handles!
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while stats_handles(&s) != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        stats_handles(&s),
        0,
        "rejected/discarded host calls must release all encoded argument handles"
    );
}

#[test]
fn bridge3_map_set_consumes_runtime_exception_on_unhashable_key() {
    let s = init_session();

    let alloc_typed: Symbol<
        '_,
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_alloc_typed").unwrap() };
    let map_set: Symbol<'_, unsafe extern "C" fn(u64, *const u8, usize, *const u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_map_set").unwrap() };
    let map_get: Symbol<
        '_,
        unsafe extern "C" fn(
            u64,
            *const u8,
            usize,
            *mut u8,
            *mut u8,
            usize,
            *mut usize,
            *mut u64,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_map_get").unwrap() };
    let map_len: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_map_len").unwrap() };

    // Allocate an empty `map<unknown, int>`.
    let map_json = br#"{"kind":"map","key":{"kind":"unknown"},"value":{"kind":"int"}}"#;
    let empty_map_payload = 0u32.to_le_bytes();
    let mut map_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                map_json.as_ptr(),
                map_json.len(),
                empty_map_payload.as_ptr(),
                empty_map_payload.len(),
                &raw mut map_h,
            )
        },
        OK
    );

    // Obtain a cyclic `Team` handle that passes `unknown` decoding but fails runtime hashing.
    let (res, cyc_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_cycle"), &empty_args());
    assert_eq!(res.status, common::RETURNED);
    let (cyc_h, _, _) = read_ref_handle(&cyc_bytes);

    let mut cyc_key = Vec::new();
    put_slot_handle(&mut cyc_key, cyc_h);
    let mut val_one = Vec::new();
    put_slot_int(&mut val_one, 1);

    let rc = unsafe {
        map_set(
            map_h,
            cyc_key.as_ptr(),
            cyc_key.len(),
            val_one.as_ptr(),
            val_one.len(),
        )
    };
    assert_eq!(rc, ERR_INVALID_OPERATION);
    let err = last_error(&s);
    assert_eq!(err["kind"], "map_error");
    assert!(
        !err["message"].as_str().unwrap_or("").is_empty(),
        "expected formatted runtime exception message, got {err}"
    );

    // The guest worker returned to the pool must have NO pending exception:
    // the very next valid write on the same map must succeed cleanly.
    let mut valid_key = Vec::new();
    put_slot_str(&mut valid_key, "ok");
    let mut valid_val = Vec::new();
    put_slot_int(&mut valid_val, 42);
    assert_eq!(
        unsafe {
            map_set(
                map_h,
                valid_key.as_ptr(),
                valid_key.len(),
                valid_val.as_ptr(),
                valid_val.len(),
            )
        },
        OK
    );

    let mut len = 0u64;
    assert_eq!(unsafe { map_len(map_h, &raw mut len) }, OK);
    assert_eq!(len, 1);

    let mut present = 0u8;
    let mut out = [0u8; 64];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    assert_eq!(
        unsafe {
            map_get(
                map_h,
                valid_key.as_ptr(),
                valid_key.len(),
                &raw mut present,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(present, 1);
    assert_eq!(out[0], SLOT_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 42);

    assert_eq!(release(&s, cyc_h), OK);
    assert_eq!(release(&s, map_h), OK);
    assert_eq!(stats_handles(&s), 0);
}

#[test]
fn bridge3_repr_bounds_dag_expansion() {
    let s = init_session();

    let alloc_typed: Symbol<
        '_,
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_alloc_typed").unwrap() };
    let repr: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_repr").unwrap() };

    let list_json = br#"{"kind":"list","of":{"kind":"unknown"}}"#;
    let mut layer_handles = Vec::with_capacity(6);

    // Layer 0: 32 copies of `"x"`.
    let mut leaf_payload = Vec::new();
    put_u32(&mut leaf_payload, 32);
    for _ in 0..32 {
        put_slot_str(&mut leaf_payload, "x");
    }
    let mut prev_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                list_json.as_ptr(),
                list_json.len(),
                leaf_payload.as_ptr(),
                leaf_payload.len(),
                &raw mut prev_h,
            )
        },
        OK
    );
    layer_handles.push(prev_h);

    // Layers 1..6: each contains 32 references to the previous layer (32^6 = 1,073,741,824 leaves).
    for _ in 1..6 {
        let mut payload = Vec::new();
        put_u32(&mut payload, 32);
        for _ in 0..32 {
            put_slot_handle(&mut payload, prev_h);
        }
        let mut next_h = 0u64;
        assert_eq!(
            unsafe {
                alloc_typed(
                    list_json.as_ptr(),
                    list_json.len(),
                    payload.as_ptr(),
                    payload.len(),
                    &raw mut next_h,
                )
            },
            OK
        );
        layer_handles.push(next_h);
        prev_h = next_h;
    }

    let started = std::time::Instant::now();
    let mut buf = vec![0u8; 4096];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    let rc = unsafe {
        repr(
            prev_h,
            buf.as_mut_ptr(),
            buf.len(),
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    let bytes = if rc == TOO_SMALL {
        take_staged(&s, take_id, out_len)
    } else {
        assert_eq!(rc, OK, "repr failed with rc={rc}");
        buf[..out_len].to_vec()
    };
    let elapsed = started.elapsed();

    let repr_str = String::from_utf8(bytes).expect("repr must be valid UTF-8");
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "DAG repr took too long: {elapsed:?}"
    );
    assert!(
        repr_str.len() <= 64 * 1024 + 3,
        "DAG repr exceeded byte budget: len={}",
        repr_str.len()
    );
    assert!(
        repr_str.starts_with('[') && repr_str.ends_with(']') && repr_str.contains("..."),
        "expected truncated list repr, got: {repr_str}"
    );

    // Also verify byte budget caps a single oversized string inside a container.
    let str_list_json = br#"{"kind":"list","of":{"kind":"string"}}"#;
    let big_str = "a".repeat(128 * 1024);
    let mut big_payload = Vec::new();
    put_u32(&mut big_payload, 1);
    put_slot_str(&mut big_payload, &big_str);
    let mut big_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                str_list_json.as_ptr(),
                str_list_json.len(),
                big_payload.as_ptr(),
                big_payload.len(),
                &raw mut big_h,
            )
        },
        OK
    );

    let rc = unsafe {
        repr(
            big_h,
            std::ptr::null_mut(),
            0,
            &raw mut out_len,
            &raw mut take_id,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    let big_repr = String::from_utf8(take_staged(&s, take_id, out_len)).unwrap();
    assert!(
        big_repr.len() <= 64 * 1024 + 3,
        "oversized string repr exceeded byte budget: len={}",
        big_repr.len()
    );
    assert!(
        big_repr.ends_with("..."),
        "expected byte-truncated repr to end with ellipsis"
    );

    assert_eq!(release(&s, big_h), OK);
    for h in layer_handles {
        assert_eq!(release(&s, h), OK);
    }
    assert_eq!(stats_handles(&s), 0);
}

#[test]
fn bridge3_failed_removal_encode_preserves_container() {
    let s = init_session();

    let list_len: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_list_len").unwrap() };
    let list_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_list_get").unwrap() };
    let list_pop: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_list_pop").unwrap() };
    let list_remove: Symbol<
        '_,
        unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_list_remove").unwrap() };
    let map_len: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_map_len").unwrap() };
    let map_has: Symbol<'_, unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32> =
        unsafe { common::lib().get(b"baml_lib_map_has").unwrap() };
    let map_delete: Symbol<
        '_,
        unsafe extern "C" fn(
            u64,
            *const u8,
            usize,
            *mut u8,
            *mut u8,
            usize,
            *mut usize,
            *mut u64,
        ) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_map_delete").unwrap() };

    // 1. List containing `[1, reflect.Type.of<baml.csv.ReaderOptions>()]`.
    //    `baml.csv.ReaderOptions` is unlisted, so encoding element 1 fails with `encode_error`.
    let (res, list_bytes) = call_sync_flat(
        &s,
        fn_id(&s.describe, "make_unencodable_list"),
        &empty_args(),
    );
    assert_eq!(res.status, common::RETURNED);
    let (list_h, kind, _) = read_ref_handle(&list_bytes);
    assert_eq!(kind, KIND_LIST);

    let mut len = 0u64;
    assert_eq!(unsafe { list_len(list_h, &raw mut len) }, OK);
    assert_eq!(len, 2);

    // `list_pop` fails to encode element 1 and must NOT remove it.
    let mut buf = [0u8; 256];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    assert_eq!(
        unsafe {
            list_pop(
                list_h,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INTERNAL
    );
    assert_eq!(last_error(&s)["kind"], "encode_error");
    assert_eq!(unsafe { list_len(list_h, &raw mut len) }, OK);
    assert_eq!(len, 2, "failed list_pop must not lose the element");

    // `list_remove(1)` also fails to encode element 1 and must NOT remove it.
    assert_eq!(
        unsafe {
            list_remove(
                list_h,
                1,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INTERNAL
    );
    assert_eq!(last_error(&s)["kind"], "encode_error");
    assert_eq!(unsafe { list_len(list_h, &raw mut len) }, OK);
    assert_eq!(len, 2, "failed list_remove must not lose the element");

    // Both elements are still intact: index 0 is `1`, index 1 is still unencodable.
    assert_eq!(
        unsafe {
            list_get(
                list_h,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(buf[0], SLOT_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 1);
    assert_eq!(
        unsafe {
            list_get(
                list_h,
                1,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INTERNAL
    );

    // Removing encodable element 0 succeeds, leaving only the unencodable element.
    assert_eq!(
        unsafe {
            list_remove(
                list_h,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(buf[0], SLOT_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 1);
    assert_eq!(unsafe { list_len(list_h, &raw mut len) }, OK);
    assert_eq!(len, 1);

    // `list_pop` on the 1-element list still fails without emptying it.
    assert_eq!(
        unsafe {
            list_pop(
                list_h,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INTERNAL
    );
    assert_eq!(unsafe { list_len(list_h, &raw mut len) }, OK);
    assert_eq!(len, 1);

    // 2. Map containing `{"keep": 42, "bad": reflect.Type.of<baml.csv.ReaderOptions>()}`.
    let (res, map_bytes) = call_sync_flat(
        &s,
        fn_id(&s.describe, "make_unencodable_map"),
        &empty_args(),
    );
    assert_eq!(res.status, common::RETURNED);
    let (map_h, kind, _) = read_ref_handle(&map_bytes);
    assert_eq!(kind, KIND_MAP);

    assert_eq!(unsafe { map_len(map_h, &raw mut len) }, OK);
    assert_eq!(len, 2);

    let mut key_bad = Vec::new();
    put_slot_str(&mut key_bad, "bad");
    let mut key_keep = Vec::new();
    put_slot_str(&mut key_keep, "keep");
    let mut key_missing = Vec::new();
    put_slot_str(&mut key_missing, "missing");

    // `map_delete("bad")` fails to encode and must NOT remove `"bad"`.
    let mut present = 0u8;
    assert_eq!(
        unsafe {
            map_delete(
                map_h,
                key_bad.as_ptr(),
                key_bad.len(),
                &raw mut present,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_INTERNAL
    );
    assert_eq!(last_error(&s)["kind"], "encode_error");
    assert_eq!(unsafe { map_len(map_h, &raw mut len) }, OK);
    assert_eq!(len, 2, "failed map_delete must not lose the entry");
    assert_eq!(
        unsafe { map_has(map_h, key_bad.as_ptr(), key_bad.len(), &raw mut present) },
        OK
    );
    assert_eq!(
        present, 1,
        "`bad` entry must still exist after failed map_delete"
    );

    // Missing-key and valid-key deletions continue to work as expected.
    assert_eq!(
        unsafe {
            map_delete(
                map_h,
                key_missing.as_ptr(),
                key_missing.len(),
                &raw mut present,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(present, 0);

    assert_eq!(
        unsafe {
            map_delete(
                map_h,
                key_keep.as_ptr(),
                key_keep.len(),
                &raw mut present,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(present, 1);
    assert_eq!(buf[0], SLOT_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 42);
    assert_eq!(unsafe { map_len(map_h, &raw mut len) }, OK);
    assert_eq!(len, 1);

    assert_eq!(release(&s, list_h), OK);
    assert_eq!(release(&s, map_h), OK);
    assert_eq!(stats_handles(&s), 0);
}

#[test]
fn bridge3_generics_and_interfaces() {
    let s = init_session();
    let lib = common::lib();
    let alloc: Symbol<unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
        unsafe { lib.get(b"baml_lib_alloc").unwrap() };
    let field_get: Symbol<
        unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { lib.get(b"baml_lib_field_get").unwrap() };
    let field_set: Symbol<unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32> =
        unsafe { lib.get(b"baml_lib_field_set").unwrap() };
    let handle_is_type: Symbol<unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32> =
        unsafe { lib.get(b"baml_lib_handle_is_type").unwrap() };
    let instantiate: Symbol<
        unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32,
    > = unsafe { lib.get(b"baml_lib_instantiate").unwrap() };

    let handle_arg = |h: u64| -> Vec<u8> {
        let mut a = Vec::new();
        put_u32(&mut a, 1);
        put_slot_handle(&mut a, h);
        a
    };
    let named_tid = type_id(&s.describe, "Named");
    let container_tid = type_id(&s.describe, "Container");
    let box_tid = type_id(&s.describe, "Box");
    let person_tid = type_id(&s.describe, "NamedPerson");
    let company_tid = type_id(&s.describe, "NamedCompany");
    let counter_tid = type_id(&s.describe, "Counter");

    // 1. Describe exposes interface fields and virtual methods.
    let named_desc = &s.describe["types"][named_tid as usize];
    assert_eq!(named_desc["kind"], "interface");
    assert_eq!(named_desc["fields"][0]["name"], "name");
    let container_desc = &s.describe["types"][container_tid as usize];
    assert_eq!(container_desc["kind"], "interface");
    assert_eq!(container_desc["type_params"], 1);
    assert_eq!(container_desc["fields"][0]["name"], "value");

    // 2. Calling an uninstantiated generic function directly is refused.
    let id_fn = fn_id(&s.describe, "identity");
    let mut id_args = Vec::new();
    put_u32(&mut id_args, 1);
    put_slot_int(&mut id_args, 42);
    let (res, _) = call_sync_flat(&s, id_fn, &id_args);
    assert_eq!(res.status, common::REFUSED);

    // 3. Allocate NamedPerson (name at slot 0) & NamedCompany (name at slot 1)
    //    and access/mutate their `name` field through `Named` interface TypeId.
    let mut p_fields = Vec::new();
    put_u32(&mut p_fields, 2);
    put_slot_str(&mut p_fields, "Alice");
    put_slot_int(&mut p_fields, 30);
    let mut person_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                person_tid,
                p_fields.as_ptr(),
                p_fields.len(),
                &raw mut person_h,
            )
        },
        OK
    );

    let mut c_fields = Vec::new();
    put_u32(&mut c_fields, 2);
    put_slot_int(&mut c_fields, 7);
    put_slot_str(&mut c_fields, "Acme");
    let mut company_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                company_tid,
                c_fields.as_ptr(),
                c_fields.len(),
                &raw mut company_h,
            )
        },
        OK
    );

    let mut ctr_fields = Vec::new();
    put_u32(&mut ctr_fields, 1);
    put_slot_int(&mut ctr_fields, 1);
    let mut counter_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                counter_tid,
                ctr_fields.as_ptr(),
                ctr_fields.len(),
                &raw mut counter_h,
            )
        },
        OK
    );

    // Pass through BAML interface return functions (`-> Named`).
    let (res, np_bytes) = call_sync_flat(
        &s,
        fn_id(&s.describe, "as_named_person"),
        &handle_arg(person_h),
    );
    assert_eq!(res.status, common::RETURNED);
    let (np_h, kind, _) = read_ref_handle(&np_bytes);
    assert_eq!(kind, KIND_INSTANCE);
    let (res, nc_bytes) = call_sync_flat(
        &s,
        fn_id(&s.describe, "as_named_company"),
        &handle_arg(company_h),
    );
    assert_eq!(res.status, common::RETURNED);
    let (nc_h, kind, _) = read_ref_handle(&nc_bytes);
    assert_eq!(kind, KIND_INSTANCE);

    // Interface field get & set via `field_get`/`field_set` with `named_tid`!
    let mut buf = vec![0u8; 4096];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    for (h, expected_before, updated, expected_label, expected_greeting) in [
        (np_h, "Alice", "Alicia", "person:Alicia", "hi:person:Alicia"),
        (
            nc_h,
            "Acme",
            "Boundary",
            "company:Boundary",
            "hi:company:Boundary",
        ),
    ] {
        assert_eq!(
            unsafe {
                field_get(
                    h,
                    named_tid,
                    0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut out_len,
                    &raw mut take_id,
                )
            },
            OK
        );
        assert_eq!(read_slot_str(&buf[..out_len]), expected_before);

        let mut new_val = Vec::new();
        put_slot_str(&mut new_val, updated);
        assert_eq!(
            unsafe { field_set(h, named_tid, 0, new_val.as_ptr(), new_val.len()) },
            OK
        );

        // Dynamic virtual method dispatch: `<dyn Named>.label`
        let (res, lbl_bytes) =
            call_sync_flat(&s, fn_id(&s.describe, "<dyn Named>.label"), &handle_arg(h));
        assert_eq!(res.status, common::RETURNED);
        assert_eq!(read_slot_str(&lbl_bytes), expected_label);

        // Dynamic virtual default method dispatch: `<dyn Named>.greeting`
        let mut g_args = Vec::new();
        put_u32(&mut g_args, 2);
        put_slot_handle(&mut g_args, h);
        put_slot_str(&mut g_args, "hi");
        let (res, greet_bytes) =
            call_sync_flat(&s, fn_id(&s.describe, "<dyn Named>.greeting"), &g_args);
        assert_eq!(res.status, common::RETURNED);
        assert_eq!(read_slot_str(&greet_bytes), expected_greeting);

        // Passing interface handle back to BAML `read_named_label(n: Named)`.
        let (res, rl_bytes) =
            call_sync_flat(&s, fn_id(&s.describe, "read_named_label"), &handle_arg(h));
        assert_eq!(res.status, common::RETURNED);
        assert_eq!(read_slot_str(&rl_bytes), expected_label);
    }

    // Non-implementing handle rejected by `field_get(..., named_tid, 0)` with ERR_TYPE_MISMATCH.
    assert_eq!(
        unsafe {
            field_get(
                counter_h,
                named_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_TYPE_MISMATCH
    );
    // Out-of-range interface field index returns ERR_FIELD_NOT_FOUND (-10).
    assert_eq!(
        unsafe {
            field_get(
                np_h,
                named_tid,
                99,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        -10
    );

    // 4. Generic interface `Container<int>` & `Container<string>`:
    //    `Box<int>` implements `Container<int>`, NOT `Container<string>`.
    let mut b_arg = Vec::new();
    put_u32(&mut b_arg, 1);
    put_slot_int(&mut b_arg, 42);
    let (res, int_box_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_int_box"), &b_arg);
    assert_eq!(res.status, common::RETURNED);
    let (int_box_h, _, _) = read_ref_handle(&int_box_bytes);

    let mut s_arg = Vec::new();
    put_u32(&mut s_arg, 1);
    put_slot_str(&mut s_arg, "hello");
    let (res, str_box_bytes) = call_sync_flat(&s, fn_id(&s.describe, "make_str_box"), &s_arg);
    assert_eq!(res.status, common::RETURNED);
    let (str_box_h, _, _) = read_ref_handle(&str_box_bytes);

    // `baml_lib_handle_is_type` checks non-generic and generic interfaces accurately!
    let check_is_type = |h: u64, ty_json: serde_json::Value| -> bool {
        let bytes = ty_json.to_string().into_bytes();
        let mut m = 0u8;
        assert_eq!(
            unsafe { handle_is_type(h, bytes.as_ptr(), bytes.len(), &raw mut m) },
            OK
        );
        m == 1
    };
    assert!(check_is_type(
        np_h,
        serde_json::json!({"kind": "interface", "id": named_tid})
    ));
    assert!(!check_is_type(
        counter_h,
        serde_json::json!({"kind": "interface", "id": named_tid})
    ));
    assert!(check_is_type(
        int_box_h,
        serde_json::json!({"kind": "interface", "id": container_tid, "args": [{"kind": "int"}]})
    ));
    assert!(!check_is_type(
        int_box_h,
        serde_json::json!({"kind": "interface", "id": container_tid, "args": [{"kind": "string"}]})
    ));
    assert!(check_is_type(
        str_box_h,
        serde_json::json!({"kind": "interface", "id": container_tid, "args": [{"kind": "string"}]})
    ));
    assert!(check_is_type(
        int_box_h,
        serde_json::json!({"kind": "class", "id": box_tid, "args": [{"kind": "int"}]})
    ));
    assert!(!check_is_type(
        int_box_h,
        serde_json::json!({"kind": "class", "id": box_tid, "args": [{"kind": "string"}]})
    ));

    // Passing `Box<string>` to `read_int_container(c: Container<int>)` is REFUSED!
    let (res, _) = call_sync_flat(
        &s,
        fn_id(&s.describe, "read_int_container"),
        &handle_arg(str_box_h),
    );
    assert_eq!(res.status, common::REFUSED);
    let (res, val_bytes) = call_sync_flat(
        &s,
        fn_id(&s.describe, "read_int_container"),
        &handle_arg(int_box_h),
    );
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(val_bytes[0], SLOT_INT);
    assert_eq!(read_u64(&val_bytes[1..9]) as i64, 42);

    // Generic interface virtual method dispatch: instantiate `<dyn Container>.get` for `int` and `string`!
    let dyn_get_id = fn_id(&s.describe, "<dyn Container>.get");
    let mut inst_buf = vec![0u8; 8192];
    let mut inst_len = 0usize;
    let mut derived_int_get = 0u64;
    let int_targs = br#"[{"kind":"int"}]"#;
    assert_eq!(
        unsafe {
            instantiate(
                dyn_get_id,
                int_targs.as_ptr(),
                int_targs.len(),
                &raw mut derived_int_get,
                inst_buf.as_mut_ptr(),
                inst_buf.len(),
                &raw mut inst_len,
            )
        },
        OK
    );
    let (res, got_int) = call_sync_flat(&s, derived_int_get, &handle_arg(int_box_h));
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(got_int[0], SLOT_INT);
    assert_eq!(read_u64(&got_int[1..9]) as i64, 42);

    // Generic interface field access on `Box<int>` via `Container` TypeId!
    assert_eq!(
        unsafe {
            field_get(
                int_box_h,
                container_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(buf[0], SLOT_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 42);
    // Writing wrong type (string into Box<int>.value via Container) is rejected!
    let mut wrong_val = Vec::new();
    put_slot_str(&mut wrong_val, "oops");
    assert_eq!(
        unsafe {
            field_set(
                int_box_h,
                container_tid,
                0,
                wrong_val.as_ptr(),
                wrong_val.len(),
            )
        },
        ERR_TYPE_MISMATCH
    );
    let mut right_val = Vec::new();
    put_slot_int(&mut right_val, 99);
    assert_eq!(
        unsafe {
            field_set(
                int_box_h,
                container_tid,
                0,
                right_val.as_ptr(),
                right_val.len(),
            )
        },
        OK
    );
    let (res, got_int2) = call_sync_flat(&s, derived_int_get, &handle_arg(int_box_h));
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(read_u64(&got_int2[1..9]) as i64, 99);

    // 5. Primitive implementing an interface (`implement Showable for int`)!
    let mut show_args = Vec::new();
    put_u32(&mut show_args, 1);
    put_slot_int(&mut show_args, 123);
    let (res, shown_bytes) = call_sync_flat(&s, fn_id(&s.describe, "show_it"), &show_args);
    assert_eq!(res.status, common::RETURNED);
    assert_eq!(read_slot_str(&shown_bytes), "int:123");

    assert_eq!(release(&s, np_h), OK);
    assert_eq!(release(&s, nc_h), OK);
    assert_eq!(release(&s, person_h), OK);
    assert_eq!(release(&s, company_h), OK);
    assert_eq!(release(&s, counter_h), OK);
    assert_eq!(release(&s, int_box_h), OK);
    assert_eq!(release(&s, str_box_h), OK);
    assert_eq!(stats_handles(&s), 0);
}

#[test]
fn bridge3_bounded_interface_field_access() {
    let s = init_session();
    let lib = common::lib();
    let alloc: Symbol<unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
        unsafe { lib.get(b"baml_lib_alloc").unwrap() };
    let alloc_typed: Symbol<
        unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
    > = unsafe { lib.get(b"baml_lib_alloc_typed").unwrap() };
    let field_get: Symbol<
        unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { lib.get(b"baml_lib_field_get").unwrap() };
    let field_set: Symbol<unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32> =
        unsafe { lib.get(b"baml_lib_field_set").unwrap() };
    let handle_is_type: Symbol<unsafe extern "C" fn(u64, *const u8, usize, *mut u8) -> i32> =
        unsafe { lib.get(b"baml_lib_handle_is_type").unwrap() };

    let named_tid = type_id(&s.describe, "Named");
    let with_marker_tid = type_id(&s.describe, "WithMarker");
    let non_marker_tid = type_id(&s.describe, "NonMarker");
    let marked_box_tid = type_id(&s.describe, "MarkedBox");

    // Allocate WithMarker and NonMarker instances.
    let mut empty_fields = Vec::new();
    put_u32(&mut empty_fields, 0);
    let mut with_marker_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                with_marker_tid,
                empty_fields.as_ptr(),
                empty_fields.len(),
                &raw mut with_marker_h,
            )
        },
        OK
    );
    let mut non_marker_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                non_marker_tid,
                empty_fields.as_ptr(),
                empty_fields.len(),
                &raw mut non_marker_h,
            )
        },
        OK
    );

    // Allocate MarkedBox<WithMarker> (satisfies `T extends Marker`).
    let ok_ty = serde_json::json!({
        "kind": "class",
        "id": marked_box_tid,
        "args": [{"kind": "class", "id": with_marker_tid}]
    })
    .to_string()
    .into_bytes();
    let mut ok_fields = Vec::new();
    put_u32(&mut ok_fields, 2);
    put_slot_str(&mut ok_fields, "alpha");
    put_slot_handle(&mut ok_fields, with_marker_h);
    let mut ok_box_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                ok_ty.as_ptr(),
                ok_ty.len(),
                ok_fields.as_ptr(),
                ok_fields.len(),
                &raw mut ok_box_h,
            )
        },
        OK
    );

    // Allocate MarkedBox<NonMarker> (violates `T extends Marker`).
    let bad_ty = serde_json::json!({
        "kind": "class",
        "id": marked_box_tid,
        "args": [{"kind": "class", "id": non_marker_tid}]
    })
    .to_string()
    .into_bytes();
    let mut bad_fields = Vec::new();
    put_u32(&mut bad_fields, 2);
    put_slot_str(&mut bad_fields, "secret");
    put_slot_handle(&mut bad_fields, non_marker_h);
    let mut bad_box_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                bad_ty.as_ptr(),
                bad_ty.len(),
                bad_fields.as_ptr(),
                bad_fields.len(),
                &raw mut bad_box_h,
            )
        },
        OK
    );

    // `handle_is_type` confirms conformance matches the generic bound.
    let named_json = serde_json::json!({"kind": "interface", "id": named_tid})
        .to_string()
        .into_bytes();
    let mut is_named = 0u8;
    assert_eq!(
        unsafe {
            handle_is_type(
                ok_box_h,
                named_json.as_ptr(),
                named_json.len(),
                &raw mut is_named,
            )
        },
        OK
    );
    assert_eq!(is_named, 1);
    assert_eq!(
        unsafe {
            handle_is_type(
                bad_box_h,
                named_json.as_ptr(),
                named_json.len(),
                &raw mut is_named,
            )
        },
        OK
    );
    assert_eq!(is_named, 0);

    // Conforming MarkedBox<WithMarker>: field_get & field_set through Named succeed.
    let mut buf = vec![0u8; 4096];
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    assert_eq!(
        unsafe {
            field_get(
                ok_box_h,
                named_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_slot_str(&buf[..out_len]), "alpha");

    let mut updated = Vec::new();
    put_slot_str(&mut updated, "beta");
    assert_eq!(
        unsafe { field_set(ok_box_h, named_tid, 0, updated.as_ptr(), updated.len()) },
        OK
    );
    assert_eq!(
        unsafe {
            field_get(
                ok_box_h,
                named_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_slot_str(&buf[..out_len]), "beta");

    // Non-conforming MarkedBox<NonMarker>: field_get & field_set through Named
    // MUST be rejected with ERR_TYPE_MISMATCH (generic bound `T extends Marker` fails).
    assert_eq!(
        unsafe {
            field_get(
                bad_box_h,
                named_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_TYPE_MISMATCH
    );
    let mut hacked = Vec::new();
    put_slot_str(&mut hacked, "mutated");
    assert_eq!(
        unsafe { field_set(bad_box_h, named_tid, 0, hacked.as_ptr(), hacked.len()) },
        ERR_TYPE_MISMATCH
    );

    // Concrete field on MarkedBox<NonMarker> remains untouched.
    assert_eq!(
        unsafe {
            field_get(
                bad_box_h,
                marked_box_tid,
                0,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_slot_str(&buf[..out_len]), "secret");

    assert_eq!(release(&s, ok_box_h), OK);
    assert_eq!(release(&s, bad_box_h), OK);
    assert_eq!(release(&s, with_marker_h), OK);
    assert_eq!(release(&s, non_marker_h), OK);
    assert_eq!(stats_handles(&s), 0);
}
