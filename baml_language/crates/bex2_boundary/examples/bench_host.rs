//! Rust benchmark host for a library built with `baml pack --native --shared`.
//!
//! The library must export `echo_int(x: int) -> int`, `birthday(p: Person) ->
//! Person`, `nap(ms: int) -> int` and `apply(f: (int) -> int, x: int) -> int`
//! (`tests/fixtures/bench.baml`). Usage:
//!
//! ```text
//! bench_host LIB int|person|async|callback SECONDS
//! ```
//!
//! `callback` = `call_sync(apply)` with a host function, one host call
//! answered with `baml_lib_reply_sync`.
//!
//! Prints one JSON line: calls made and nanoseconds per call (one thread,
//! calls back to back; `async` = `baml_lib_call` then wait on the wake fd and
//! `baml_lib_next_event`, with `nap(0)`).
#![allow(
    unsafe_code,
    clippy::print_stdout,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]

#[cfg(unix)]
fn main() {
    imp::main();
}

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
mod imp {
    use std::time::{Duration, Instant};

    #[repr(C)]
    #[derive(Default)]
    struct Res {
        call: u64,
        status: u32,
        kind: u32,
        len: u64,
        reply: u64,
        host_fn: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Ev {
        call: u64,
        kind: u32,
        status: u32,
        len: u64,
        reply: u64,
        host_fn: u64,
    }

    type InitFn = unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32;
    type DescribeFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
    type CallFn = unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64;
    type CallSyncFn =
        unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut Res) -> i32;
    type WakeFdFn = unsafe extern "C" fn() -> i32;
    type ReplySyncFn =
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;
    type NextEventFn = unsafe extern "C" fn(*mut Ev, *mut u8, usize) -> i32;

    fn person_args() -> Vec<u8> {
        let mut w = vec![1u8];
        let s = |w: &mut Vec<u8>, s: &str| {
            w.extend_from_slice(&(s.len() as u32).to_le_bytes());
            w.extend_from_slice(s.as_bytes());
        };
        s(&mut w, "Ada");
        w.extend_from_slice(&36i64.to_le_bytes());
        w.extend_from_slice(&2u32.to_le_bytes());
        s(&mut w, "math");
        s(&mut w, "engines");
        s(&mut w, "12 Main St");
        w.extend_from_slice(&12345i64.to_le_bytes());
        w.push(1);
        s(&mut w, "Countess");
        w
    }

    /// Decodes a `Person` result the way generated code would (into owned strings).
    fn decode_person(b: &[u8]) -> (String, i64, Vec<String>, String, i64, Option<String>) {
        let mut pos = 0usize;
        let rd_u32 = |pos: &mut usize| {
            let v = u32::from_le_bytes(b[*pos..*pos + 4].try_into().unwrap());
            *pos += 4;
            v as usize
        };
        let rd_i64 = |pos: &mut usize| {
            let v = i64::from_le_bytes(b[*pos..*pos + 8].try_into().unwrap());
            *pos += 8;
            v
        };
        let rd_str = |pos: &mut usize| {
            let n = rd_u32(pos);
            let s = String::from_utf8(b[*pos..*pos + n].to_vec()).unwrap();
            *pos += n;
            s
        };
        let name = rd_str(&mut pos);
        let age = rd_i64(&mut pos);
        let n = rd_u32(&mut pos);
        let tags = (0..n).map(|_| rd_str(&mut pos)).collect();
        let street = rd_str(&mut pos);
        let zip = rd_i64(&mut pos);
        let has = b[pos];
        pos += 1;
        let nick = (has == 1).then(|| rd_str(&mut pos));
        (name, age, tags, street, zip, nick)
    }

    pub(super) fn main() {
        let args: Vec<String> = std::env::args().collect();
        let (path, what, secs) = (&args[1], args[2].as_str(), args[3].parse::<f64>().unwrap());
        // SAFETY: loading a library built by `baml build --shared`.
        // Keep loaded until process exit (`baml_lib.h` prohibits `dlclose`).
        let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(path) }.unwrap());
        // SAFETY: the symbols have the C signatures of `baml_lib.h`.
        unsafe {
            let init: InitFn = *lib.get(b"baml_lib_init").unwrap();
            let describe: DescribeFn = *lib.get(b"baml_lib_describe").unwrap();
            let call: CallFn = *lib.get(b"baml_lib_call").unwrap();
            let call_sync: CallSyncFn = *lib.get(b"baml_lib_call_sync").unwrap();
            let wake_fd: WakeFdFn = *lib.get(b"baml_lib_wake_fd").unwrap();
            let next_event: NextEventFn = *lib.get(b"baml_lib_next_event").unwrap();
            let reply_sync: ReplySyncFn = *lib.get(b"baml_lib_reply_sync").unwrap();
            assert_eq!(
                init(
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut()
                ),
                0
            );
            let n = describe(std::ptr::null_mut(), 0);
            let mut doc = vec![0u8; n];
            describe(doc.as_mut_ptr(), n);
            let doc: serde_json::Value = serde_json::from_slice(&doc).unwrap();
            let id = |name: &str| {
                doc["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|f| f["name"] == name)
                    .map_or(u64::MAX, |f| f["id"].as_u64().unwrap())
            };
            let mut out = vec![0u8; 4096];
            let mut res = Res::default();
            let int_args = {
                let mut v = vec![1u8];
                v.extend_from_slice(&7i64.to_le_bytes());
                v
            };
            let nap_args = {
                let mut v = vec![1u8];
                v.extend_from_slice(&0i64.to_le_bytes());
                v
            };
            let person = person_args();
            let (echo, bday, nap, apply) = (id("echo_int"), id("birthday"), id("nap"), id("apply"));
            // `apply(host function 1, 7)`.
            let apply_args = {
                let mut v = vec![1u8, 1u8];
                v.extend_from_slice(&1u64.to_le_bytes());
                v.push(1);
                v.extend_from_slice(&7i64.to_le_bytes());
                v
            };
            let fd = wake_fd();
            let mut one = || match what {
                "int" => {
                    call_sync(
                        0,
                        echo,
                        int_args.as_ptr(),
                        int_args.len(),
                        0,
                        out.as_mut_ptr(),
                        out.len(),
                        &raw mut res,
                    );
                    assert_eq!(res.status, 0);
                    let v = i64::from_le_bytes(out[..8].try_into().unwrap());
                    assert_eq!(v, 7);
                }
                "person" => {
                    call_sync(
                        0,
                        bday,
                        person.as_ptr(),
                        person.len(),
                        0,
                        out.as_mut_ptr(),
                        out.len(),
                        &raw mut res,
                    );
                    assert_eq!(res.status, 0);
                    let p = decode_person(&out[..res.len as usize]);
                    assert_eq!(p.1, 37);
                }
                "async" => {
                    let c = call(0, nap, nap_args.as_ptr(), nap_args.len(), 0);
                    loop {
                        let mut ev = Ev::default();
                        let rc = next_event(&raw mut ev, out.as_mut_ptr(), out.len());
                        if rc == 0 {
                            assert_eq!(ev.call, c);
                            assert_eq!(ev.kind, 1, "expected FINISHED event, got kind={}", ev.kind);
                            assert_eq!(
                                ev.status, 0,
                                "expected RETURNED status, got status={}",
                                ev.status
                            );
                            assert_eq!(ev.len, 8, "expected i64 result");
                            let v = i64::from_le_bytes(out[..8].try_into().unwrap());
                            assert_eq!(v, 0);
                            break;
                        }
                        let mut pfd = libc::pollfd {
                            fd,
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        libc::poll(&raw mut pfd, 1, 1000);
                    }
                }
                "callback" => {
                    let mut rc = call_sync(
                        0,
                        apply,
                        apply_args.as_ptr(),
                        apply_args.len(),
                        0,
                        out.as_mut_ptr(),
                        out.len(),
                        &raw mut res,
                    );
                    while rc == 6 {
                        // One argument, an int: answer it doubled.
                        let x = i64::from_le_bytes(out[5..13].try_into().unwrap());
                        let mut answer = vec![2u8];
                        answer.extend_from_slice(&(x * 2).to_le_bytes());
                        rc = reply_sync(
                            res.reply,
                            0,
                            answer.as_ptr(),
                            answer.len(),
                            out.as_mut_ptr(),
                            out.len(),
                            &raw mut res,
                        );
                    }
                    assert_eq!((rc, res.status), (0, 0));
                    assert_eq!(i64::from_le_bytes(out[..8].try_into().unwrap()), 14);
                    // Drain any queued HOST_FN_DROPPED events so long runs do not grow the queue.
                    let mut ev = Ev::default();
                    while next_event(&raw mut ev, out.as_mut_ptr(), out.len()) == 0 {}
                }
                other => panic!("unknown benchmark {other}"),
            };
            for _ in 0..10_000 {
                one();
            }
            let limit = Duration::from_secs_f64(secs);
            let (mut n, t0) = (0u64, Instant::now());
            while t0.elapsed() < limit {
                for _ in 0..1000 {
                    one();
                }
                n += 1000;
            }
            let dt = t0.elapsed();
            println!(
                "{{\"host\": \"rust\", \"what\": \"{what}\", \"calls\": {n}, \"ns_per_call\": {:.1}}}",
                dt.as_nanos() as f64 / n as f64
            );
        }
    }
}
