//! Library-level codec benchmark: `call_sync` on a library packed
//! from `tests/fixtures/codec_bench.baml`, no SDK. Usage:
//!
//! ```text
//! codec_bench LIB SECONDS ROUNDS [CASE...]
//! ```
//!
//! Prints one line per case per round, then a table of medians (ns/call).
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

    use serde_json::Value as Json;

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

    type InitFn = unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32;
    type DescribeFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
    type CallSyncFn =
        unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut Res) -> i32;

    struct Lib {
        call_sync: CallSyncFn,
        doc: Json,
        out: Vec<u8>,
    }

    impl Lib {
        fn func(&self, name: &str) -> &Json {
            self.doc["functions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["name"] == name)
                .unwrap_or_else(|| panic!("no function {name}"))
        }
        fn id(&self, name: &str) -> u64 {
            self.func(name)["id"].as_u64().unwrap()
        }
        fn call(&mut self, id: u64, args: &[u8]) -> usize {
            let mut res = Res::default();
            // SAFETY: valid buffers of the given lengths.
            let rc = unsafe {
                (self.call_sync)(
                    0,
                    id,
                    args.as_ptr(),
                    args.len(),
                    0,
                    self.out.as_mut_ptr(),
                    self.out.len(),
                    &raw mut res,
                )
            };
            assert_eq!(rc, 0, "call_sync rc {rc}");
            assert_eq!(
                res.status,
                0,
                "status {}: {}",
                res.status,
                String::from_utf8_lossy(&self.out[..(res.len as usize).min(self.out.len())])
            );
            assert!(res.len as usize <= self.out.len(), "result too big");
            res.len as usize
        }
    }

    /// Rewrites a library → host value of described type `ty` into the host
    /// → library form (a union member as tag 16 + index + typed value).
    fn transcode(doc: &Json, ty: &Json, r: &[u8], pos: &mut usize, w: &mut Vec<u8>) {
        fn copy(r: &[u8], pos: &mut usize, n: usize, w: &mut Vec<u8>) {
            w.extend_from_slice(&r[*pos..*pos + n]);
            *pos += n;
        }
        macro_rules! take {
            ($n:expr, $w:expr) => {{
                let n = $n;
                copy(r, pos, n, $w)
            }};
        }
        let u32_at = |pos: usize| u32::from_le_bytes(r[pos..pos + 4].try_into().unwrap()) as usize;
        match ty["kind"].as_str().unwrap() {
            "int" | "float" => take!(8, w),
            "bool" => take!(1, w),
            "string" => {
                let n = u32_at(*pos);
                take!(4 + n, w);
            }
            "enum" => take!(4, w),
            // A literal's typed form is empty (its value is its type).
            "literal" | "null" => {}
            "optional" => {
                let present = r[*pos];
                take!(1, w);
                if present == 1 {
                    transcode(doc, &ty["of"], r, pos, w);
                }
            }
            "union" => {
                let i = u32_at(*pos);
                *pos += 4;
                w.push(16);
                w.extend_from_slice(&(i as u32).to_le_bytes());
                transcode(doc, &ty["members"][i], r, pos, w);
            }
            "list" => {
                let n = u32_at(*pos);
                take!(4, w);
                for _ in 0..n {
                    transcode(doc, &ty["of"], r, pos, w);
                }
            }
            "map" => {
                let n = u32_at(*pos);
                take!(4, w);
                for _ in 0..n {
                    transcode(doc, &ty["key"], r, pos, w);
                    transcode(doc, &ty["value"], r, pos, w);
                }
            }
            "class" => {
                let def = &doc["types"][ty["id"].as_u64().unwrap() as usize];
                for f in def["fields"].as_array().unwrap() {
                    transcode(doc, &f["type"], r, pos, w);
                }
            }
            other => panic!("cannot transcode {other}"),
        }
    }

    fn arg_int(n: i64) -> Vec<u8> {
        let mut v = vec![1u8];
        v.extend_from_slice(&n.to_le_bytes());
        v
    }

    fn median(xs: &mut [f64]) -> f64 {
        xs.sort_by(f64::total_cmp);
        xs[xs.len() / 2]
    }

    pub(super) fn main() {
        let args: Vec<String> = std::env::args().collect();
        let path = &args[1];
        let secs: f64 = args[2].parse().unwrap();
        let rounds: usize = args[3].parse().unwrap();
        let only: Vec<&str> = args[4..].iter().map(String::as_str).collect();
        // SAFETY: loading a library built by `baml build --shared`.
        // Keep loaded until process exit (`baml_lib.h` prohibits `dlclose`).
        let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(path) }.unwrap());
        // SAFETY: the symbols have the C signatures of `baml_lib.h`.
        let mut l = unsafe {
            let init: InitFn = *lib.get(b"baml_lib_init").unwrap();
            let describe: DescribeFn = *lib.get(b"baml_lib_describe").unwrap();
            let call_sync: CallSyncFn = *lib.get(b"baml_lib_call_sync").unwrap();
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
            Lib {
                call_sync,
                doc: serde_json::from_slice(&doc).unwrap(),
                out: vec![0u8; 1 << 20],
            }
        };
        // An input as the library builds it, rewritten to the host form.
        let input_of = |l: &mut Lib, make: &str, make_args: &[u8]| -> Vec<u8> {
            let id = l.id(make);
            let n = l.call(id, make_args);
            let ret = l.func(make)["returns"].clone();
            let mut w = vec![1u8];
            let mut pos = 0;
            let bytes = l.out[..n].to_vec();
            transcode(&l.doc, &ret, &bytes, &mut pos, &mut w);
            assert_eq!(pos, n, "{make}: transcode read the whole result");
            w
        };
        let ints = input_of(&mut l, "make_ints", &arg_int(1000));
        let strs = input_of(&mut l, "make_strs", &arg_int(1000));
        let profile = input_of(&mut l, "make_profile", &[]);
        let people = input_of(&mut l, "make_people", &arg_int(100));
        let wide = input_of(&mut l, "make_wide", &[]);
        let n1000 = arg_int(1000);
        let n100 = arg_int(100);
        let int7 = arg_int(7);
        println!(
            "input bytes: ints {}, strs {}, profile {}, people {}, wide {}",
            ints.len(),
            strs.len(),
            profile.len(),
            people.len(),
            wide.len()
        );
        let cases: Vec<(&str, &str, &[u8])> = vec![
            ("echo_int", "echo_int", &int7),
            ("ints.echo", "echo_ints", &ints),
            ("ints.sink", "sink_ints", &ints),
            ("ints.make", "make_ints", &n1000),
            ("ints.make_sink", "make_sink_ints", &n1000),
            ("strs.echo", "echo_strs", &strs),
            ("strs.sink", "sink_strs", &strs),
            ("strs.make", "make_strs", &n1000),
            ("strs.make_sink", "make_sink_strs", &n1000),
            ("profile.echo", "echo_profile", &profile),
            ("profile.sink", "sink_profile", &profile),
            ("profile.make", "make_profile", &[]),
            ("profile.make_sink", "make_sink_profile", &[]),
            ("people.echo", "echo_people", &people),
            ("people.sink", "sink_people", &people),
            ("people.make", "make_people", &n100),
            ("people.make_sink", "make_sink_people", &n100),
            ("wide.echo", "echo_wide", &wide),
            ("wide.sink", "sink_wide", &wide),
            ("wide.make", "make_wide", &[]),
            ("wide.make_sink", "make_sink_wide", &[]),
        ];
        let cases: Vec<_> = cases
            .into_iter()
            .filter(|(label, _, _)| only.is_empty() || only.iter().any(|o| label.starts_with(o)))
            .collect();
        let ids: Vec<u64> = cases.iter().map(|(_, f, _)| l.id(f)).collect();
        // Results come back equal to the input (echo cases).
        for ((label, _, a), id) in cases.iter().zip(&ids) {
            let n = l.call(*id, a);
            if std::path::Path::new(label)
                .extension()
                .is_some_and(|e| e == "echo")
            {
                let mut pos = 0;
                let mut w = vec![1u8];
                let ret =
                    l.func(cases.iter().find(|c| c.0 == *label).unwrap().1)["returns"].clone();
                let bytes = l.out[..n].to_vec();
                transcode(&l.doc, &ret, &bytes, &mut pos, &mut w);
                assert_eq!(&w, a, "{label}: the value comes back");
            }
        }
        let mut samples: Vec<Vec<f64>> = vec![Vec::new(); cases.len()];
        for round in 0..rounds {
            // Alternate the order by round.
            let order: Vec<usize> = if round % 2 == 0 {
                (0..cases.len()).collect()
            } else {
                (0..cases.len()).rev().collect()
            };
            for i in order {
                let (label, _, a) = cases[i];
                let id = ids[i];
                for _ in 0..500 {
                    l.call(id, a);
                }
                let limit = Duration::from_secs_f64(secs);
                let (mut n, t0) = (0u64, Instant::now());
                while t0.elapsed() < limit {
                    for _ in 0..100 {
                        l.call(id, a);
                    }
                    n += 100;
                }
                let ns = t0.elapsed().as_nanos() as f64 / n as f64;
                println!("{{\"round\": {round}, \"case\": \"{label}\", \"ns\": {ns:.1}}}");
                samples[i].push(ns);
            }
        }
        println!("| case | median ns/call |");
        println!("|---|---|");
        for (i, (label, _, _)) in cases.iter().enumerate() {
            println!("| {label} | {:.0} |", median(&mut samples[i]));
        }
    }
}
