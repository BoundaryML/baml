//! End-to-end runtime tests for single-owner mutability, `mut` parameter
//! copy-back, `ReadOnly<T>` / `.readonly()` / `.clone()`, and `Mutex<T>`.

use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[tokio::test]
async fn mut_param_copy_back_primitives_structs_fields_and_containers() {
    let output = baml_test!(
        r#"
        class Inner {
            x: int,
        }

        class Outer {
            inner: Inner,
            tag: string,
        }

        function inc(mut n: int) -> void throws never {
            n += 1;
        }

        function inc_twice(mut n: int) -> void throws never {
            inc(mut n);
            inc(mut n);
        }

        function replace_inner(mut inner: Inner, next: int) -> void throws never {
            inner = Inner { x: next };
        }

        function append_label(mut s: string, suffix: string) -> void throws never {
            s = s + suffix;
        }

        function main() -> int throws never {
            let n = 10;
            inc(mut n);
            inc_twice(mut n);

            let o = Outer { inner: Inner { x: 1 }, tag: "hi" };
            replace_inner(mut o.inner, 20);
            append_label(mut o.tag, "!");

            let arr: int[] = [100, 200, 300];
            inc(mut arr[1]);

            let m: map<string, int> = { "k": 5 };
            inc_twice(mut m["k"]);

            let cb = (mut v: int) -> void throws never {
                v *= 3;
            };
            let z = 4;
            cb(mut z);

            // n=13, o.inner.x=20, o.tag.length()=3, arr[1]=201, m["k"]=7, z=12 => 256
            n + o.inner.x + o.tag.length() + arr[1] + m["k"] + z
        }
        "#
    );
    assert_eq!(output.result.unwrap(), BexExternalValue::Int(256));
}

#[tokio::test]
async fn mut_param_writeback_survives_throw_and_defer() {
    let output = baml_test!(
        r#"
        class Boom {
            msg: string,
        }

        function mutate_then_throw(mut n: int, mut log: string[]) -> void throws Boom {
            defer {
                n += 100;
                log.push("callee_defer");
            };
            n += 10;
            log.push("before_throw");
            throw Boom { msg: "fail" };
        }

        function main() -> int throws never {
            let n = 1;
            let log: string[] = [];
            mutate_then_throw(mut n, mut log) catch (_) {
                let _: Boom => null,
            };
            // n should be 1 + 10 + 100 = 111; log should have 2 entries.
            if (log.length() != 2) {
                return -1;
            }
            if (log[0] != "before_throw" || log[1] != "callee_defer") {
                return -2;
            }
            n
        }
        "#
    );
    assert_eq!(output.result.unwrap(), BexExternalValue::Int(111));
}

#[tokio::test]
async fn readonly_zero_copy_sharing_and_clone_independence() {
    let output = baml_test!(
        r#"
        class Bag {
            items: int[],

            function sum(self: ReadOnly<Self>) -> int throws never {
                let total = 0;
                for (let i = 0; i < self.items.length(); i += 1) {
                    total += self.items[i];
                }
                total
            }
        }

        function main() -> int throws never {
            let b = Bag { items: [1, 2, 3] };
            let ro = b.readonly();
            // Multiple uses of `ro` do not move it.
            let s1 = ro.sum();
            let ro2 = ro;
            let s2 = ro2.sum();
            // `.clone()` produces a fresh mutable copy without affecting `ro`.
            let fresh = ro.clone();
            fresh.items.push(100);
            let s3 = fresh.readonly().sum();
            let s4 = ro.sum();
            // 6 + 6 + 106 + 6 = 124
            s1 + s2 + s3 + s4
        }
        "#
    );
    assert_eq!(output.result.unwrap(), BexExternalValue::Int(124));
}

#[tokio::test]
async fn mutex_interior_mutability_shared_clone_exception_safety_and_concurrency() {
    let output = baml_test!(
        r#"
        class Oops {
            code: int,
        }

        function main() -> int throws never {
            let m: baml.sync.Mutex<int> = baml.sync.Mutex.new(10);
            let m2 = m.clone();

            // Mutation via `m2` is observed via `m` (shared handle, not deep-copied).
            m2.with((mut v) -> void throws never {
                v += 5;
            });
            let after_add = m.with((mut v) -> int throws never { v });
            if (after_add != 15) {
                return -1;
            }

            // `replace` returns the old value and installs the new one.
            let prev = m.replace(20);
            if (prev != 15) {
                return -2;
            }

            // Exception inside `with` still releases the lock (no deadlock).
            m.with((mut v) -> void throws Oops {
                v += 7;
                throw Oops { code: 1 };
            }) catch (_) {
                let _: Oops => null,
            };
            let after_throw = m.with((mut v) -> int throws never { v });
            if (after_throw != 27) {
                return -3;
            }

            // Concurrent increments across spawned tasks are serialized by Mutex.
            let counter: baml.sync.Mutex<int> = baml.sync.Mutex.new(0);
            let tasks: baml.future.Future<void, never>[] = [];
            for (let i = 0; i < 8; i += 1) {
                let handle = counter.clone();
                tasks.push(spawn {
                    for (let j = 0; j < 25; j += 1) {
                        handle.with((mut c) -> void throws never {
                            c += 1;
                        });
                    }
                });
            }
            for (let t in tasks) {
                await t;
            }
            counter.with((mut c) -> int throws never { c })
        }
        "#
    );
    assert_eq!(output.result.unwrap(), BexExternalValue::Int(200));
}
