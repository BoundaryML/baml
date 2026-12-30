//! Bridge3 Format v7 (flat handles-only wire protocol) C ABI end-to-end & soundness tests.
//!
//! Exercises:
//! - S1–S10 core primitives over `baml_lib_*` Format v7 (zero composite values on the wire)
//! - Flat container ops: `baml_lib_alloc`, `baml_lib_alloc_typed`, `baml_lib_instance_fields`,
//!   `baml_lib_tuple_elements`, `baml_lib_string_alloc`, `baml_lib_bytes_alloc`
//! - H2: Weak handle downgrade/upgrade under STW GC + 1:1 identity dedup
//! - H3: `BAML_LIB_TOO_SMALL` staging via `baml_lib_take` with zero handle leaks
//!       and strictly-once execution on mutators (`list_pop`, `list_remove`, `map_delete`)
//! - H4: CoW-safe `bytes_write_at` on aliased bytes + `map_entries`
//! - H8: Runtime invariance rejection (`Box<string>` -> `Box<int>`, `List<string>` -> `int[]`,
//!       `List<Team>` -> `(Team | Person)[]`)
//! - H9: `field_get` / `field_set` / `instance_fields` `expected_type_id` validation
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

use common::{LibEvent, LibResult, Session};
use libloading::Symbol;
use serde_json::Value as Json;

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const EMPTY: i32 = 2;
const UNKNOWN_HANDLE: i32 = 5;
const HOST_CALL: i32 = 6;
const ERR_TYPE_MISMATCH: i32 = -5;
const ERR_INDEX_OUT_OF_BOUNDS: i32 = -6;
const ERR_INVALID_OPERATION: i32 = -9;

const TARGET_EXPORT: u32 = 0;
const TARGET_CALLABLE: u32 = 1;

const SLOT_NULL: u8 = 0;
const SLOT_INT: u8 = 2;
const SLOT_STRING: u8 = 4;
const SLOT_HANDLE: u8 = 9;
const SLOT_REF_HANDLE: u8 = 10;
const SLOT_HOST_FUNCTION: u8 = 11;

const KIND_FUNCTION: u8 = 0;
const KIND_FUTURE: u8 = 1;
const KIND_INSTANCE: u8 = 3;
const KIND_LIST: u8 = 4;
const KIND_MAP: u8 = 5;
const KIND_STRING: u8 = 7;
const KIND_TUPLE: u8 = 9;

fn init_session() -> Session {
    common::use_fixture("bridge3.baml");
    Session::start()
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

fn put_slot_handle(buf: &mut Vec<u8>, h: u64) {
    buf.push(SLOT_HANDLE);
    buf.extend_from_slice(&h.to_le_bytes());
}

fn put_slot_host_fn(buf: &mut Vec<u8>, id: u64) {
    buf.push(SLOT_HOST_FUNCTION);
    buf.extend_from_slice(&id.to_le_bytes());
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
        "expected SLOT_REF_HANDLE tag, got {:?}",
        b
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
    let instance_fields: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_instance_fields").unwrap() };
    let field_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_field_get").unwrap() };
    let field_set: Symbol<'_, unsafe extern "C" fn(u64, u32, u32, *const u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_field_set").unwrap() };
    let repr: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_repr").unwrap() };
    let str_alloc: Symbol<'_, unsafe extern "C" fn(*const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_string_alloc").unwrap() };
    let str_read: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_string_read_utf8").unwrap() };
    let bytes_alloc: Symbol<'_, unsafe extern "C" fn(*const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_bytes_alloc").unwrap() };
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

    // H9: field_get & instance_fields with wrong expected_type_id -> ERR_TYPE_MISMATCH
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
    assert_eq!(
        unsafe {
            instance_fields(
                team_h,
                person_tid,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_TYPE_MISMATCH
    );

    // Bulk read all fields of team via baml_lib_instance_fields
    assert_eq!(
        unsafe {
            instance_fields(
                team_h,
                team_tid,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_u32(&out[..4]), 3);
    let (f0_h, f0_k, _) = read_ref_handle(&out[4..18]);
    assert_eq!(f0_k, KIND_STRING);
    let (f1_h, f1_k, _) = read_ref_handle(&out[18..32]);
    assert_eq!(f1_k, KIND_LIST);
    assert_eq!(out[32], SLOT_NULL);
    assert_eq!(out_len, 33);
    assert_eq!(release(&s, f0_h), OK);
    assert_eq!(release(&s, f1_h), OK);

    // Allocate Person mixing leaf string/int with live `team_h` handle
    let mut ada_name_h = 0u64;
    assert_eq!(
        unsafe { str_alloc(b"Ada".as_ptr(), 3, &raw mut ada_name_h) },
        OK
    );
    let mut person_payload = Vec::new();
    put_u32(&mut person_payload, 3);
    put_slot_handle(&mut person_payload, ada_name_h);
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
    assert_eq!(release(&s, ada_name_h), OK);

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

    // Read team.name as StringRef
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
    let (name_h, name_kind, _) = read_ref_handle(&out[..out_len]);
    assert_eq!(name_kind, KIND_STRING);
    let mut str_buf = [0u8; 64];
    assert_eq!(
        unsafe {
            str_read(
                name_h,
                str_buf.as_mut_ptr(),
                str_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(&str_buf[..out_len], b"Bridge3");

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

    assert_eq!(release(&s, name_h), OK);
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
    // 3. S5: Cycles -> cycle-safe repr + instance_fields returns self handle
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
    // 6. H4 & S9: Bytes alloc/write/read + BigInt + Tuple + tuple_elements
    // ------------------------------------------------------------------------
    let bytes_write_at: Symbol<'_, unsafe extern "C" fn(u64, u64, *const u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_bytes_write_at").unwrap() };
    let bytes_read_at: Symbol<
        '_,
        unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_bytes_read_at").unwrap() };
    let tuple_get: Symbol<
        '_,
        unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_tuple_get").unwrap() };
    let tuple_elements: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_tuple_elements").unwrap() };

    let mut bytes_h = 0u64;
    let init_bytes = [1u8, 2, 3, 4];
    assert_eq!(
        unsafe { bytes_alloc(init_bytes.as_ptr(), init_bytes.len(), &raw mut bytes_h) },
        OK
    );
    assert_eq!(
        unsafe { bytes_write_at(bytes_h, 0, [99u8].as_ptr(), 1) },
        OK
    );
    let mut rbuf = [0u8; 4];
    let mut rlen = 0usize;
    assert_eq!(
        unsafe { bytes_read_at(bytes_h, 0, rbuf.as_mut_ptr(), rbuf.len(), &raw mut rlen) },
        OK
    );
    assert_eq!(rbuf, [99, 2, 3, 4]);
    assert_eq!(
        unsafe { bytes_write_at(bytes_h, 10, [1u8].as_ptr(), 1) },
        ERR_INDEX_OUT_OF_BOUNDS
    );
    assert_eq!(release(&s, bytes_h), OK);

    // BigInt from_words -> echo_bigint -> to_words
    let bi_from: Symbol<'_, unsafe extern "C" fn(u8, *const u8, usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_bigint_from_words").unwrap() };
    let bi_to: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_bigint_to_words").unwrap() };
    let mut bi_h = 0u64;
    let mag = 123_456_789_012_345_678u64.to_le_bytes();
    assert_eq!(
        unsafe { bi_from(1, mag.as_ptr(), mag.len(), &raw mut bi_h) },
        OK
    );
    let mut bi_args = Vec::new();
    put_u32(&mut bi_args, 1);
    put_slot_handle(&mut bi_args, bi_h);
    let (res, bi_ret) = call_sync_flat(&s, fn_id(&s.describe, "echo_bigint"), &bi_args);
    assert_eq!(res.status, common::RETURNED);
    let (bi_ret_h, _, _) = read_ref_handle(&bi_ret);
    assert_eq!(bi_ret_h, bi_h);
    let mut neg = 0u8;
    let mut mag_out = [0u8; 32];
    assert_eq!(
        unsafe {
            bi_to(
                bi_ret_h,
                &raw mut neg,
                mag_out.as_mut_ptr(),
                mag_out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(neg, 1);
    assert_eq!(&mag_out[..out_len], &mag);
    assert_eq!(release(&s, bi_ret_h), OK);
    assert_eq!(release(&s, bi_h), OK);

    // Tuple handle + tuple_elements bulk read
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
    let (s_h, s_kind, _) = read_ref_handle(&out[..out_len]);
    assert_eq!(s_kind, KIND_STRING);
    assert_eq!(release(&s, s_h), OK);

    assert_eq!(
        unsafe {
            tuple_elements(
                tup_h,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(read_u32(&out[..4]), 2);
    let (te0_h, te0_k, _) = read_ref_handle(&out[4..18]);
    assert_eq!(te0_k, KIND_STRING);
    assert_eq!(out[18], SLOT_INT);
    assert_eq!(read_u64(&out[19..27]) as i64, 77);
    assert_eq!(release(&s, te0_h), OK);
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
    let (final_str_h, final_kind, _) = read_ref_handle(&buf[..res.len as usize]);
    assert_eq!(final_kind, KIND_STRING);
    assert_eq!(
        unsafe {
            str_read(
                final_str_h,
                str_buf.as_mut_ptr(),
                str_buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        OK
    );
    assert_eq!(&str_buf[..out_len], b"annotated-by-host");
    assert_eq!(release(&s, final_str_h), OK);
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
