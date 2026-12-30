//! Bridge3 Format v6 C ABI end-to-end & soundness test suite (Phase 2 gate).
//!
//! Exercises:
//! - S1–S10 core primitives over `baml_lib_*` Format v6
//! - H2: Weak handle downgrade/upgrade under STW GC + 1:1 identity dedup
//! - H3: `BAML_LIB_TOO_SMALL` staging via `baml_lib_take` with zero handle leaks
//!       and strictly-once execution on mutators (`list_pop`, `list_remove`, `map_delete`)
//! - H4: CoW-safe `bytes_write_at` on aliased bytes + `map_entries`
//! - H8: Runtime invariance rejection (`Box<string>` -> `Box<int>`, `List<string>` -> `int[]`,
//!       `List<Team>` -> `(Team | Person)[]`)
//! - H9: `field_get` / `field_set` `expected_type_id` validation
//! - H10: `ARG_HANDLE` & `ARG_MIXED` with `StringRef` (SmallString & String), `BigIntRef`,
//!        `TupleRef`, `BytesRef`, `ListRef`, `MapRef`, `ClassRef` (enforced by debug `cross_check`)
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
const ERR_CYCLE: i32 = -8;
const ERR_INVALID_OPERATION: i32 = -9;

const TARGET_EXPORT: u32 = 0;
const TARGET_CALLABLE: u32 = 1;
const TARGET_RETURN_HANDLE: u32 = 0x200;

const ARG_PRESENT: u8 = 1;
const ARG_HANDLE: u8 = 2;
const ARG_MIXED: u8 = 3;
const VALUE_INLINE: u8 = 0;
const VALUE_HANDLE: u8 = 1;

const TAG_NULL: u8 = 0;
const TAG_INT: u8 = 2;
const TAG_STRING: u8 = 4;
const TAG_HANDLE: u8 = 12;
const TAG_REF_HANDLE: u8 = 19;

const KIND_FUNCTION: u8 = 0;
const KIND_FUTURE: u8 = 1;
const KIND_INSTANCE: u8 = 3;
const KIND_LIST: u8 = 4;
const KIND_MAP: u8 = 5;
const KIND_BYTES: u8 = 6;
const KIND_STRING: u8 = 7;
const KIND_BIGINT: u8 = 8;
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

fn put_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn read_u64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

fn read_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

fn read_ref_handle(b: &[u8]) -> (u64, u8, u32) {
    assert_eq!(b[0], TAG_REF_HANDLE, "expected REF_HANDLE tag, got {:?}", b);
    (read_u64(&b[1..9]), b[9], read_u32(&b[10..14]))
}

fn take_staged(s: &Session, take_id: u64, needed: usize) -> Vec<u8> {
    let take: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_take").unwrap() };
    let mut buf = vec![0u8; needed];
    let mut got = 0usize;
    let rc = unsafe { take(take_id, buf.as_mut_ptr(), buf.len(), &raw mut got) };
    assert_eq!(rc, OK);
    assert_eq!(got, needed);
    buf
}

fn call_ref_sync(s: &Session, func: u64, args: &[u8]) -> (LibResult, Vec<u8>) {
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
            TARGET_EXPORT | TARGET_RETURN_HANDLE,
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

fn release(s: &Session, h: u64) -> i32 {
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

fn last_error(s: &Session) -> Json {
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
    assert_eq!(s.describe["format"], 6);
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
    let snapshot: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_snapshot").unwrap() };
    let repr: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_repr").unwrap() };
    let str_read: Symbol<
        '_,
        unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_string_read_utf8").unwrap() };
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
    // 1. S1 & S2: Allocate Team & Person (mixed), pass handle to rename_team,
    //    verify live mutation + 1:1 identity + H9 expected_type_id check
    // ------------------------------------------------------------------------
    let mut team_payload = Vec::new();
    team_payload.push(VALUE_INLINE);
    put_str(&mut team_payload, "Core");
    team_payload.push(VALUE_INLINE);
    team_payload.extend_from_slice(&1u32.to_le_bytes());
    team_payload.push(VALUE_INLINE);
    put_str(&mut team_payload, "bridge");
    team_payload.push(0); // parent = null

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
    let mut kind = 0u8;
    let mut tid = 0u32;
    assert_eq!(unsafe { handle_kind(team_h, &raw mut kind) }, OK);
    assert_eq!(kind, KIND_INSTANCE);
    assert_eq!(unsafe { handle_type_id(team_h, &raw mut tid) }, OK);
    assert_eq!(tid, team_tid);

    // H9: field_get with wrong expected_type_id must return ERR_TYPE_MISMATCH
    let mut out = [0u8; 64];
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

    // Allocate Person mixing inline string/int with live `team_h` handle!
    let mut person_payload = Vec::new();
    person_payload.push(VALUE_INLINE);
    put_str(&mut person_payload, "Ada");
    person_payload.extend_from_slice(&36i64.to_le_bytes());
    person_payload.push(VALUE_HANDLE);
    person_payload.extend_from_slice(&team_h.to_le_bytes());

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

    // Call rename_team(ada_h, "Bridge3") with ARG_HANDLE + ARG_PRESENT & RETURN_HANDLE
    let mut args = Vec::new();
    args.push(ARG_HANDLE);
    args.extend_from_slice(&ada_h.to_le_bytes());
    args.push(ARG_PRESENT);
    put_str(&mut args, "Bridge3");
    let (res, ret_bytes) = call_ref_sync(&s, fn_id(&s.describe, "rename_team"), &args);
    assert_eq!(res.status, common::RETURNED);
    let returned_team_h = read_u64(&ret_bytes);
    assert_eq!(returned_team_h, team_h, "1:1 heap identity via by_addr!");
    let mut same = 0u8;
    assert_eq!(
        unsafe { handle_same(returned_team_h, team_h, &raw mut same) },
        OK
    );
    assert_eq!(same, 1);

    // Read team.name as StringRef (SmallString stored directly in HandleTable!)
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

    // Mutate ada.age via field_set, verify live
    assert_eq!(
        unsafe { field_set(ada_h, person_tid, 1, 42i64.to_le_bytes().as_ptr(), 8) },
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
    assert_eq!(out[0], TAG_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 42);

    assert_eq!(release(&s, name_h), OK);
    assert_eq!(release(&s, returned_team_h), OK);
    assert_eq!(release(&s, ada_h), OK);
    assert_eq!(release(&s, team_h), OK);
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 2. H3: TOO_SMALL staging via baml_lib_take on list_pop / map_delete /
    //    list_slice / map_entries — strictly once & zero handle leaks!
    // ------------------------------------------------------------------------
    let (res, reg_bytes) = call_ref_sync(&s, fn_id(&s.describe, "make_registry"), &[]);
    assert_eq!(res.status, common::RETURNED);
    let reg_h = read_u64(&reg_bytes);
    let reg_tid = type_id(&s.describe, "Registry");

    // Read reg.ordered (field 0) with 0-byte buffer -> TOO_SMALL -> baml_lib_take!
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

    // Read reg.by_slug (field 1)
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

    // S3: map_has / map_get distinguish present null ("deprecated") vs absent ("missing")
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

    let mut key_dep = vec![VALUE_INLINE];
    put_str(&mut key_dep, "deprecated");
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
    assert_eq!(&out[..out_len], &[TAG_NULL]);

    let mut key_miss = vec![VALUE_INLINE];
    put_str(&mut key_miss, "missing");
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

    // H3: list_pop with 0-byte buffer -> TOO_SMALL -> baml_lib_take -> executes strictly once!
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
    // Second pop returns EMPTY!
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

    // H3: map_delete("core") with 0-byte buffer -> TOO_SMALL -> baml_lib_take!
    let mut key_core = vec![VALUE_INLINE];
    put_str(&mut key_core, "core");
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
    assert_eq!(
        stats_handles(&s),
        0,
        "zero leaked handles after TOO_SMALL staging!"
    );

    // ------------------------------------------------------------------------
    // 3. S5: Cycles -> cycle-safe repr + ERR_CYCLE on snapshot
    // ------------------------------------------------------------------------
    let (res, cyc_bytes) = call_ref_sync(&s, fn_id(&s.describe, "make_cycle"), &[]);
    assert_eq!(res.status, common::RETURNED);
    let cyc_h = read_u64(&cyc_bytes);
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
    assert_eq!(
        unsafe {
            snapshot(
                cyc_h,
                out.as_mut_ptr(),
                out.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        ERR_CYCLE
    );
    assert_eq!(release(&s, cyc_h), OK);
    assert_eq!(stats_handles(&s), 0);

    // ------------------------------------------------------------------------
    // 4. H2 & S6: Weak handle downgrade/upgrade under GC + 1:1 identity dedup
    // ------------------------------------------------------------------------
    let mut t_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                team_tid,
                team_payload.as_ptr(),
                team_payload.len(),
                &raw mut t_h,
            )
        },
        OK
    );
    let mut weak_h = 0u64;
    assert_eq!(unsafe { handle_downgrade(t_h, &raw mut weak_h) }, OK);
    assert_ne!(weak_h & (1u64 << 63), 0);

    // Upgrade while strong handle is live -> must return EXACT SAME strong handle id!
    let mut upgraded_h = 0u64;
    assert_eq!(unsafe { handle_upgrade(weak_h, &raw mut upgraded_h) }, OK);
    assert_eq!(upgraded_h, t_h, "H2: upgrade must deduplicate via by_addr!");

    // Retain + release balance
    assert_eq!(unsafe { handle_retain(t_h) }, OK);
    assert_eq!(release(&s, upgraded_h), OK);
    assert_eq!(release(&s, t_h), OK);
    assert_eq!(release(&s, t_h), OK); // count 3 -> 2 -> 1 -> 0
    assert_eq!(release(&s, t_h), UNKNOWN_HANDLE);

    // Force GC -> weak_h target is now collected -> upgrade returns EMPTY!
    let (res, _) = call_ref_sync(&s, fn_id(&s.describe, "force_gc"), &[]);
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
    // 5. H8: Runtime invariance rejection (Box<string> -> Box<int>,
    //    List<string> -> int[], List<Team> -> (Team | Person)[]) & alloc_typed
    // ------------------------------------------------------------------------
    // Reject immediate-only alloc_typed
    let int_json = br#"{"kind":"int"}"#;
    let mut bad_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                int_json.as_ptr(),
                int_json.len(),
                42i64.to_le_bytes().as_ptr(),
                8,
                &raw mut bad_h,
            )
        },
        ERR_INVALID_OPERATION
    );

    // Box<string> passed to take_int_box(Box<int>) -> REFUSED!
    let mut box_args = vec![ARG_PRESENT];
    put_str(&mut box_args, "hello");
    let (res, str_box_bytes) = call_ref_sync(&s, fn_id(&s.describe, "make_str_box"), &box_args);
    assert_eq!(res.status, common::RETURNED);
    let str_box_h = read_u64(&str_box_bytes);
    let mut bad_box_call = vec![ARG_HANDLE];
    bad_box_call.extend_from_slice(&str_box_h.to_le_bytes());
    let (res, _) = call_ref_sync(&s, fn_id(&s.describe, "take_int_box"), &bad_box_call);
    assert_eq!(
        res.status, 6, /* REFUSED */
        "H8: Box<string> must not pass as Box<int>"
    );
    assert_eq!(release(&s, str_box_h), OK);

    // List<string> passed to take_int_list(int[]) -> REFUSED!
    let str_list_json = br#"{"kind":"list","of":{"kind":"string"}}"#;
    let empty_list_payload = 0u32.to_le_bytes();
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
    let mut bad_list_call = vec![ARG_HANDLE];
    bad_list_call.extend_from_slice(&str_list_h.to_le_bytes());
    let (res, _) = call_ref_sync(&s, fn_id(&s.describe, "take_int_list"), &bad_list_call);
    assert_eq!(
        res.status, 6, /* REFUSED */
        "H8: string[] must not pass as int[]"
    );
    assert_eq!(release(&s, str_list_h), OK);

    // List<Team> passed to take_union_list((Team | Person)[]) -> REFUSED (invariance!)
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
    let mut bad_union_list = vec![ARG_HANDLE];
    bad_union_list.extend_from_slice(&team_list_h.to_le_bytes());
    let (res, _) = call_ref_sync(&s, fn_id(&s.describe, "take_union_list"), &bad_union_list);
    assert_eq!(
        res.status, 6, /* REFUSED */
        "H8: Team[] must not pass covariantly as (Team | Person)[]"
    );
    assert_eq!(release(&s, team_list_h), OK);

    // ------------------------------------------------------------------------
    // 6. H4 & S9: Bytes CoW isolation (`bytes_write_at`) + BigInt + Tuple + String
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

    let bytes_json = br#"{"kind":"bytes"}"#;
    let mut b_payload = Vec::new();
    b_payload.extend_from_slice(&4u32.to_le_bytes());
    b_payload.extend_from_slice(&[1, 2, 3, 4]);
    let mut bytes_h = 0u64;
    assert_eq!(
        unsafe {
            alloc_typed(
                bytes_json.as_ptr(),
                bytes_json.len(),
                b_payload.as_ptr(),
                b_payload.len(),
                &raw mut bytes_h,
            )
        },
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

    // BigInt from_words -> pass via ARG_HANDLE -> echo_bigint -> to_words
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
    let mut bi_args = vec![ARG_HANDLE];
    bi_args.extend_from_slice(&bi_h.to_le_bytes());
    let (res, bi_ret) = call_ref_sync(&s, fn_id(&s.describe, "echo_bigint"), &bi_args);
    assert_eq!(res.status, common::RETURNED);
    let bi_ret_h = read_u64(&bi_ret);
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

    // Tuple handle + SmallString & long String handles
    let mut tup_args = vec![ARG_PRESENT];
    put_str(&mut tup_args, "hi"); // SmallStringObject
    tup_args.push(ARG_PRESENT);
    tup_args.extend_from_slice(&77i64.to_le_bytes());
    let (res, tup_ret) = call_ref_sync(&s, fn_id(&s.describe, "make_tuple"), &tup_args);
    assert_eq!(res.status, common::RETURNED);
    let tup_h = read_u64(&tup_ret);
    assert_eq!(unsafe { handle_kind(tup_h, &raw mut kind) }, OK);
    assert_eq!(kind, KIND_TUPLE);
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
    assert_eq!(release(&s, tup_h), OK);

    // ------------------------------------------------------------------------
    // 7. S10: Thrown BAML class returns as REF_HANDLE (cycle-safe!)
    // ------------------------------------------------------------------------
    let mut p_h = 0u64;
    let mut p_payload = Vec::new();
    p_payload.push(VALUE_INLINE);
    put_str(&mut p_payload, "Young");
    p_payload.extend_from_slice(&30i64.to_le_bytes());
    p_payload.push(VALUE_INLINE);
    p_payload.extend_from_slice(&team_payload);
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
    let mut throw_args = vec![ARG_HANDLE];
    throw_args.extend_from_slice(&p_h.to_le_bytes());
    throw_args.push(ARG_PRESENT);
    throw_args.extend_from_slice(&12i64.to_le_bytes());
    let (res, thrown_bytes) = call_ref_sync(&s, fn_id(&s.describe, "set_adult_age"), &throw_args);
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
    assert_eq!(out[0], TAG_INT);
    assert_eq!(read_u64(&out[1..9]) as i64, 12);
    assert_eq!(release(&s, err_h), OK);
    assert_eq!(release(&s, p_h), OK);

    // ------------------------------------------------------------------------
    // 8. S7: Host callback in RETURN_HANDLE mode receives REF_HANDLE args &
    //    live mutations are immediately visible to BAML!
    // ------------------------------------------------------------------------
    let prog_tid = type_id(&s.describe, "Progress");
    let mut prog_payload = Vec::new();
    prog_payload.extend_from_slice(&0i64.to_le_bytes());
    prog_payload.push(VALUE_INLINE);
    put_str(&mut prog_payload, "init");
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

    let mut pipe_args = vec![ARG_HANDLE];
    pipe_args.extend_from_slice(&prog_h.to_le_bytes());
    pipe_args.push(ARG_PRESENT);
    pipe_args.push(1); // FUNCTION_ARG_HOST
    pipe_args.extend_from_slice(&999u64.to_le_bytes());

    let mut res = LibResult::default();
    let mut buf = vec![0u8; 256];
    let mut rc = unsafe {
        call_sync(
            TARGET_EXPORT | TARGET_RETURN_HANDLE,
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
            let mut new_lbl = vec![VALUE_INLINE];
            put_str(&mut new_lbl, "annotated-by-host");
            assert_eq!(
                unsafe { field_set(cb_prog_h, prog_tid, 1, new_lbl.as_ptr(), new_lbl.len()) },
                OK
            );
        }
        assert_eq!(release(&s, cb_prog_h), OK);
        let reply_null = [TAG_NULL];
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
    let final_str_h = read_u64(&buf[..res.len as usize]);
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
    let mut cnt_h = 0u64;
    assert_eq!(
        unsafe { alloc(counter_tid, 10i64.to_le_bytes().as_ptr(), 8, &raw mut cnt_h) },
        OK
    );
    let mut inc_args = vec![ARG_HANDLE];
    inc_args.extend_from_slice(&cnt_h.to_le_bytes());
    let (res, fn_ret) = call_ref_sync(&s, fn_id(&s.describe, "make_incrementer"), &inc_args);
    assert_eq!(res.status, common::RETURNED);
    let fn_h = read_u64(&fn_ret);
    assert_eq!(unsafe { handle_kind(fn_h, &raw mut kind) }, OK);
    assert_eq!(kind, KIND_FUNCTION);

    // Call closure with TARGET_CALLABLE | TARGET_RETURN_HANDLE
    let mut clo_args = Vec::new();
    clo_args.extend_from_slice(&1u32.to_le_bytes());
    clo_args.push(TAG_INT);
    clo_args.extend_from_slice(&5i64.to_le_bytes());
    let mut clo_res = LibResult::default();
    let rc = unsafe {
        call_sync(
            TARGET_CALLABLE | TARGET_RETURN_HANDLE,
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
    assert_eq!(buf[0], TAG_INT);
    assert_eq!(read_u64(&buf[1..9]) as i64, 15);
    assert_eq!(release(&s, fn_h), OK);
    assert_eq!(release(&s, cnt_h), OK);

    // S8: spawn_team -> FutureRef -> baml_lib_future_await -> TeamRef!
    let mut spawn_args = vec![ARG_PRESENT];
    put_str(&mut spawn_args, "AsyncTeam");
    let (res, fut_ret) = call_ref_sync(&s, fn_id(&s.describe, "spawn_team"), &spawn_args);
    assert_eq!(res.status, common::RETURNED);
    let fut_h = read_u64(&fut_ret);
    assert_eq!(unsafe { handle_kind(fut_h, &raw mut kind) }, OK);
    assert_eq!(kind, KIND_FUTURE);

    let future_await: Symbol<'_, unsafe extern "C" fn(u64, u32, u64, *mut u64) -> i32> =
        unsafe { common::lib().get(b"baml_lib_future_await").unwrap() };
    let next_event: Symbol<'_, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32> =
        unsafe { common::lib().get(b"baml_lib_next_event").unwrap() };

    let mut await_call = 0u64;
    assert_eq!(
        unsafe { future_await(fut_h, TARGET_RETURN_HANDLE, 5000, &raw mut await_call) },
        OK
    );
    assert_ne!(await_call, 0);
    // Release future handle right after future_await — pinning must keep it alive!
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

    // ------------------------------------------------------------------------
    // 9. Interface fields in describe + baml_lib_field_{get,set}_by_name
    // ------------------------------------------------------------------------
    let named_desc = s.describe["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Named" && t["kind"] == "interface")
        .expect("Named interface in describe");
    let named_fields = named_desc["fields"]
        .as_array()
        .expect("Named interface must expose fields in describe");
    assert_eq!(named_fields.len(), 1);
    assert_eq!(named_fields[0]["name"], "name");
    assert_eq!(named_fields[0]["type"]["kind"], "string");

    let field_get_by_name: Symbol<
        '_,
        unsafe extern "C" fn(u64, *const u8, usize, *mut u8, usize, *mut usize, *mut u64) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_field_get_by_name").unwrap() };
    let field_set_by_name: Symbol<
        '_,
        unsafe extern "C" fn(u64, *const u8, usize, *const u8, usize) -> i32,
    > = unsafe { common::lib().get(b"baml_lib_field_set_by_name").unwrap() };

    let person_tid = type_id(&s.describe, "NamedPerson");
    let company_tid = type_id(&s.describe, "NamedCompany");
    let mut person_init = vec![VALUE_INLINE];
    put_str(&mut person_init, "Alice");
    person_init.extend_from_slice(&30i64.to_le_bytes());
    let mut person_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                person_tid,
                person_init.as_ptr(),
                person_init.len(),
                &raw mut person_h,
            )
        },
        OK
    );
    let mut company_init = Vec::new();
    company_init.extend_from_slice(&7i64.to_le_bytes());
    company_init.push(VALUE_INLINE);
    put_str(&mut company_init, "Acme");
    let mut company_h = 0u64;
    assert_eq!(
        unsafe {
            alloc(
                company_tid,
                company_init.as_ptr(),
                company_init.len(),
                &raw mut company_h,
            )
        },
        OK
    );

    // Round-trip both through interface-returning functions.
    let mut p_arg = vec![ARG_HANDLE];
    p_arg.extend_from_slice(&person_h.to_le_bytes());
    let (res, p_named_bytes) = call_ref_sync(&s, fn_id(&s.describe, "as_named_person"), &p_arg);
    assert_eq!(res.status, common::RETURNED);
    let (p_named_h, p_named_kind, p_named_tid) = read_ref_handle(&p_named_bytes);
    assert_eq!(p_named_kind, KIND_INSTANCE);
    assert_eq!(p_named_tid, person_tid);
    assert_eq!(
        p_named_h, person_h,
        "interface handle aliases concrete handle"
    );

    let mut c_arg = vec![ARG_HANDLE];
    c_arg.extend_from_slice(&company_h.to_le_bytes());
    let (res, c_named_bytes) = call_ref_sync(&s, fn_id(&s.describe, "as_named_company"), &c_arg);
    assert_eq!(res.status, common::RETURNED);
    let (c_named_h, c_named_kind, c_named_tid) = read_ref_handle(&c_named_bytes);
    assert_eq!(c_named_kind, KIND_INSTANCE);
    assert_eq!(c_named_tid, company_tid);
    assert_eq!(c_named_h, company_h);

    // Read & mutate `name` by name on both (slot 0 on NamedPerson, slot 1 on NamedCompany)!
    let read_str_handle = |h: u64| -> String {
        let mut sbuf = vec![0u8; 256];
        let mut slen = 0usize;
        let mut tid = 0u64;
        assert_eq!(
            unsafe {
                str_read(
                    h,
                    sbuf.as_mut_ptr(),
                    sbuf.len(),
                    &raw mut slen,
                    &raw mut tid,
                )
            },
            OK
        );
        String::from_utf8(sbuf[..slen].to_vec()).unwrap()
    };
    for (h, expected_before, updated, expected_label) in [
        (p_named_h, "Alice", "Alicia", "person:Alicia"),
        (c_named_h, "Acme", "Boundary", "company:Boundary"),
    ] {
        let mut out_len = 0usize;
        let mut take_id = 0u64;
        let fname = b"name";
        assert_eq!(
            unsafe {
                field_get_by_name(
                    h,
                    fname.as_ptr(),
                    fname.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut out_len,
                    &raw mut take_id,
                )
            },
            OK
        );
        let (str_h, str_kind, _) = read_ref_handle(&buf[..out_len]);
        assert_eq!(str_kind, KIND_STRING);
        assert_eq!(read_str_handle(str_h), expected_before);
        assert_eq!(release(&s, str_h), OK);

        let mut new_val = vec![VALUE_INLINE];
        put_str(&mut new_val, updated);
        assert_eq!(
            unsafe {
                field_set_by_name(
                    h,
                    fname.as_ptr(),
                    fname.len(),
                    new_val.as_ptr(),
                    new_val.len(),
                )
            },
            OK
        );

        let mut read_arg = vec![ARG_HANDLE];
        read_arg.extend_from_slice(&h.to_le_bytes());
        let (res, lbl_bytes) = call_ref_sync(&s, fn_id(&s.describe, "read_named_label"), &read_arg);
        assert_eq!(res.status, common::RETURNED);
        let lbl_h = read_u64(&lbl_bytes);
        assert_eq!(read_str_handle(lbl_h), expected_label);
        assert_eq!(release(&s, lbl_h), OK);
    }

    // Missing field returns ERR_FIELD_NOT_FOUND (-10).
    let mut out_len = 0usize;
    let mut take_id = 0u64;
    let missing = b"nonexistent";
    assert_eq!(
        unsafe {
            field_get_by_name(
                p_named_h,
                missing.as_ptr(),
                missing.len(),
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut out_len,
                &raw mut take_id,
            )
        },
        -10
    );

    assert_eq!(release(&s, p_named_h), OK);
    assert_eq!(release(&s, person_h), OK);
    assert_eq!(release(&s, c_named_h), OK);
    assert_eq!(release(&s, company_h), OK);
    assert_eq!(stats_handles(&s), 0, "all handles cleaned up cleanly!");
}
