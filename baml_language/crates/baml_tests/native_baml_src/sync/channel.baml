class SyncCounter {
    n: int,
}

function sync_sleep(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

// ─── Channel<T> ──────────────────────────────────────────────────────────────

class ChannelBox {
    label: string,
    seq: int,
}

function channel_negative_capacity() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(-1) catch (e) {
        baml.errors.InvalidArgument => return "invalid_arg",
    };
    let _ = ch;
    "ok"
}

test "Channel.bounded rejects negative capacity" {
    assert.equal(channel_negative_capacity(), "invalid_arg")
}

function channel_bounded_basic_and_fifo() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    let init_empty = ch.is_empty();
    let init_full = ch.is_full();
    let cap = ch.capacity();

    ch.try_send(10);
    ch.try_send(20);
    let mid_len = ch.len();
    let mid_full = ch.is_full();

    let full_err = (ch.try_send(30) catch (e) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    let full_hit = match (full_err) {
        let s: string => s,
        _ => "sent",
    };

    let a = ch.try_recv();
    let b = ch.try_recv();
    let empty_err = (ch.try_recv() catch (e) {
        baml.sync.ChannelEmpty => -1,
        baml.sync.ChannelClosed => -2,
    });

    `${init_empty}/${init_full}/${cap ?? -1}/${mid_len}/${mid_full}/${full_hit}/${a},${b}/${empty_err}/${ch.is_empty()}`
}

test "bounded channel FIFO, len, capacity, is_empty, is_full, try_send/try_recv" {
    assert.equal(
        channel_bounded_basic_and_fifo(),
        "true/false/2/2/true/full/10,20/-1/true",
    )
}

function channel_unbounded_basic() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    let cap = ch.capacity();
    let i = 0;
    while (i < 50) {
        ch.send(i);
        i += 1;
    }
    let len_before = ch.len();
    let full_while_loaded = ch.is_full();
    let sum = 0;
    while (!ch.is_empty()) {
        sum += ch.recv();
    }
    let cap_s = match (cap) {
        null => "null",
        let n: int => `${n}`,
    };
    `${cap_s}/${len_before}/${full_while_loaded}/${sum}/${ch.len()}`
}

test "unbounded channel grows dynamically and never reports full" {
    assert.equal(channel_unbounded_basic(), "null/50/false/1225/0")
}

function channel_backpressure_ordering() -> int[] {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    let prod = spawn {
        let i = 1;
        while (i <= 12) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };
    let out: int[] = [];
    for (let x in ch) {
        out.push(x);
    }
    await prod;
    out
}

test "bounded channel backpressure preserves strict FIFO ordering" {
    assert.equal(channel_backpressure_ordering(), [
        1,
        2,
        3,
        4,
        5,
        6,
        7,
        8,
        9,
        10,
        11,
        12,
    ])
}

function channel_rendezvous_semantics() -> string {
    let ch: baml.sync.Channel<string> = baml.sync.Channel.bounded(0);
    let cap = ch.capacity();
    let empty0 = ch.is_empty();
    let full0 = ch.is_full();

    let no_recv = (ch.try_send("nope") catch (_) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    let no_recv_s = match (no_recv) {
        let s: string => s,
        _ => "sent",
    };

    let no_send = ch.try_recv() catch (_) {
        baml.sync.ChannelEmpty => "empty",
        baml.sync.ChannelClosed => "closed",
    };

    // Spawn a sender that parks on rendezvous offer; try_recv succeeds once sender is parked.
    let s1 = spawn { ch.send("offer-1") };
    let got1 = "";
    let done1 = false;
    while (!done1) {
        let attempt = ch.try_recv() catch (_) {
            baml.sync.ChannelEmpty => null,
            baml.sync.ChannelClosed => "closed",
        };
        if let v: string = attempt {
            got1 = v;
            done1 = true;
        } else {
            sync_sleep(2);
        }
    }
    await s1;

    // Spawn a receiver that parks on rendezvous; try_send succeeds once receiver is parked.
    let r2 = spawn { ch.recv() };
    let sent2 = false;
    while (!sent2) {
        let ok = true;
        let _ = (ch.try_send("offer-2") catch (_) {
            baml.sync.ChannelFull => {
                ok = false;
            },
            baml.sync.ChannelClosed => {
                ok = false;
            },
        });
        if (ok) {
            sent2 = true;
        } else {
            sync_sleep(2);
        }
    }
    let got2 = await r2;

    `${cap ?? -1}/${empty0}/${full0}/${no_recv_s}/${no_send}/${got1}/${got2}`
}

test "rendezvous channel (capacity 0) try_send/try_recv and handoff" {
    assert.equal(
        channel_rendezvous_semantics(),
        "0/true/true/full/empty/offer-1/offer-2",
    )
}

function channel_close_idempotent_wakes_and_drains() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    ch.send(100);
    ch.send(200);

    // Parked sender on full bounded channel must wake with ChannelClosed when closed.
    let parked_sender = spawn {
        let res = "sent";
        let _ = (ch.send(300) catch (_) {
            baml.sync.ChannelClosed => {
                res = "closed";
            },
        });
        res
    };

    // Rendezvous channel with parked offer must also wake with ChannelClosed when closed.
    let rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);
    let parked_offer = spawn {
        let res = "sent";
        let _ = (rch.send(400) catch (_) {
            baml.sync.ChannelClosed => {
                res = "closed";
            },
        });
        res
    };

    sync_sleep(15);
    ch.close();
    ch.close(); // idempotent
    rch.close();
    rch.close();

    let s_res = await parked_sender;
    let r_res = await parked_offer;

    // Subsequent send throws ChannelClosed.
    let after_send = "sent";
    let _ = (ch.send(500) catch (_) {
        baml.sync.ChannelClosed => {
            after_send = "closed";
        },
    });

    // Buffered items [100, 200] remain drainable, then Closed.
    let drained: int[] = [];
    for (let v in ch) {
        drained.push(v);
    }
    let after_recv = ch.recv() catch (_) {
        baml.sync.ChannelClosed => -99,
    };

    `${ch.is_closed()}/${s_res}/${r_res}/${after_send}/${drained.length()}:${drained[0]},${drained[1]}/${after_recv}`
}

test "close is idempotent, wakes parked senders, and drains buffered items" {
    assert.equal(
        channel_close_idempotent_wakes_and_drains(),
        "true/closed/closed/closed/2:100,200/-99",
    )
}

function channel_nullable_iteration_and_adapters() -> string {
    let ch: baml.sync.Channel<int?> = baml.sync.Channel.unbounded();
    ch.send(1);
    ch.send(null);
    ch.send(2);
    ch.send(null);
    ch.send(3);
    ch.close();

    let seen: string[] = [];
    for (let x in ch) {
        match (x) {
            null => seen.push("null"),
            let n: int => seen.push(`${n}`),
        }
    }

    // Iterator adapters (`take` and `filter`) on Channel<int>.
    let ch2: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    let i = 1;
    while (i <= 10) {
        ch2.send(i);
        i += 1;
    }
    ch2.close();
    let evens = ch2
        .filter((x: int) -> bool { x % 2 == 0 })
        .take(3)
        .collect();

    `${seen.join(",")}|${evens.length()}:${evens[0]},${evens[1]},${evens[2]}`
}

test "nullable Channel<int?> iteration and iterator adapters" {
    assert.equal(
        channel_nullable_iteration_and_adapters(),
        "1,null,2,null,3|3:2,4,6",
    )
}

function channel_timeouts_all_cases() -> string {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);

    // 1. recv_timeout hits Timeout with timeout_type == "channel_recv"
    let r_to_type = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(15)) catch (e) {
        baml.errors.Timeout => {
            r_to_type = e.timeout_type;
            0
        },
        baml.sync.ChannelClosed => {
            r_to_type = "closed";
            0
        },
    });

    // 2. Non-positive recv_timeout checks non-blocking path first: succeeds if buffered, else Timeout.
    ch.send(77);
    let nonpos_ok = ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => -1,
        baml.sync.ChannelClosed => -2,
    };
    let nonpos_to = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(-5)) catch (e) {
        baml.errors.Timeout => {
            nonpos_to = e.timeout_type;
            0
        },
        baml.sync.ChannelClosed => {
            nonpos_to = "closed";
            0
        },
    });

    // 3. recv_timeout wakes early when item arrives.
    let delayed = spawn {
        sync_sleep(10);
        ch.send(88);
    };
    let early_val = ch.recv_timeout(baml.time.Duration.from_seconds(2)) catch (_) {
        baml.errors.Timeout => -1,
        baml.sync.ChannelClosed => -2,
    };
    await delayed;

    // 4. send_timeout hits Timeout with timeout_type == "channel_send" when full.
    ch.send(1);
    let s_to_type = "";
    let _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(15)) catch (e) {
        baml.errors.Timeout => {
            s_to_type = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_to_type = "closed";
        },
    });

    // 5. Non-positive send_timeout on full channel throws Timeout without suspending.
    let s_nonpos = "";
    let _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(0)) catch (e) {
        baml.errors.Timeout => {
            s_nonpos = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_nonpos = "closed";
        },
    });

    // 6. ChannelClosed wins over Timeout on closed channel (both send_timeout and recv_timeout).
    let _ = ch.recv();
    ch.close();
    let closed_send = "";
    let _ = (ch.send_timeout(3, baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => {
            closed_send = "timeout";
        },
        baml.sync.ChannelClosed => {
            closed_send = "closed";
        },
    });
    let closed_recv = "";
    let _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => {
            closed_recv = "timeout";
            0
        },
        baml.sync.ChannelClosed => {
            closed_recv = "closed";
            0
        },
    });

    `${r_to_type}/${nonpos_ok}/${nonpos_to}/${early_val}/${s_to_type}/${s_nonpos}/${closed_send}/${closed_recv}`
}

test "channel send_timeout and recv_timeout semantics" {
    assert.equal(
        channel_timeouts_all_cases(),
        "channel_recv/77/channel_recv/88/channel_send/channel_send/closed/closed",
    )
}

function channel_cancel_and_conservation_stress() -> int {
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(3);
    let total = 80;
    let producer = spawn {
        let i = 1;
        while (i <= total) {
            ch.send(i);
            i += 1;
        }
        ch.close();
    };

    let sum = SyncCounter { n: 0 };
    let guard = baml.sync.Semaphore.new(1) catch (_) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    };
    let w = 0;
    while (w < 20) {
        let f = spawn {
            let v = ch.recv() catch (_) {
                baml.sync.ChannelClosed => 0,
            };
            guard.with(() -> void {
                sum.n += v;
            });
        };
        if (w % 2 == 0) {
            let _ = f.cancel();
        }
        let _ = (await f) catch (_) {
            baml.panics.Cancelled => null,
        };
        w += 1;
    }

    for (let x in ch) {
        guard.with(() -> void {
            sum.n += x;
        });
    }
    await producer;
    sum.n
}

test "cancelling channel receivers never drops in-flight items" {
    assert.equal(channel_cancel_and_conservation_stress(), 3240)
}

function channel_cancel_parked_senders_and_rendezvous() -> string {
    // 1. Parked sender on full bounded channel cancelled without blocking subsequent senders.
    let ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    ch.send(10);
    let parked_s = spawn {
        ch.send(20);
        "sent"
    };
    sync_sleep(10);
    let _ = parked_s.cancel();
    let s_outcome = (await parked_s) catch (_) {
        baml.panics.Cancelled => "cancelled",
    };
    let a = ch.recv();
    ch.send(30);
    let b = ch.recv();

    // 2. Parked rendezvous offer cancelled cleanly; subsequent offer still pairs.
    let rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);
    let parked_r_send = spawn {
        rch.send(999);
        "sent"
    };
    sync_sleep(10);
    let _ = parked_r_send.cancel();
    let r_outcome = (await parked_r_send) catch (_) {
        baml.panics.Cancelled => "cancelled",
    };
    let next_sender = spawn { rch.send(42) };
    let r_val = rch.recv();
    await next_sender;

    `${s_outcome}/${a},${b}/${r_outcome}/${r_val}`
}

test "cancelling parked senders and rendezvous offers leaves channel healthy" {
    assert.equal(
        channel_cancel_parked_senders_and_rendezvous(),
        "cancelled/10,30/cancelled/42",
    )
}

function channel_gc_and_deep_copy_and_reflection() -> string {
    let ch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(4);
    let alias = baml.deep_copy(ch);

    // Push freshly allocated objects into buf via `ch`, trigger GC, read via `alias`!
    ch.send(ChannelBox {
        label: "heap-box-alpha-long-payload",
        seq: 1,
    });
    ch.send(ChannelBox {
        label: "heap-box-beta-long-payload",
        seq: 2,
    });
    baml.sys.collect_garbage();
    let b1 = alias.recv();
    let b2 = alias.recv();

    // Parked rendezvous sender holding a freshly allocated object across GC.
    let rch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(0);
    let r_sender = spawn {
        rch.send(ChannelBox {
            label: "rendezvous-heap-box-gamma-payload",
            seq: 3,
        });
    };
    sync_sleep(10);
    baml.sys.collect_garbage();
    let b3 = rch.recv();
    await r_sender;

    // Reified generic type reflection: `is Channel<int>` vs `is Channel<string>`.
    let ich_typed: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    let ich: unknown = ich_typed;
    let is_int_ch = ich is baml.sync.Channel<int>;
    let is_str_ch = ich is baml.sync.Channel<string>;
    let ty_eq = reflect.Type.of_value(ich) == reflect.Type.of<baml.sync.Channel<int>>();

    `${b1.label}:${b1.seq}|${b2.label}:${b2.seq}|${b3.label}:${b3.seq}|${is_int_ch}/${is_str_ch}/${ty_eq}`
}

test "channel survives GC, shares handle on deep_copy, and preserves reified T" {
    assert.equal(
        channel_gc_and_deep_copy_and_reflection(),
        "heap-box-alpha-long-payload:1|heap-box-beta-long-payload:2|rendezvous-heap-box-gamma-payload:3|true/false/true",
    )
}

function channel_error_and_done_payload_types() -> string {
    // Regression: Channel<ChannelClosed>, Channel<ChannelEmpty>, and Channel<Done>
    // must deliver those values intact without misclassifying them as errors or Done.
    let ch_closed: baml.sync.Channel<baml.sync.ChannelClosed> = baml.sync.Channel.bounded(3);
    ch_closed.send(baml.sync.ChannelClosed {
        message: "payload-a",
    });
    ch_closed.send(baml.sync.ChannelClosed {
        message: "payload-b",
    });
    ch_closed.send(baml.sync.ChannelClosed {
        message: "payload-c",
    });
    ch_closed.close();

    let a = ch_closed.try_recv().message;
    let b = ch_closed.recv_timeout(baml.time.Duration.from_milliseconds(10)).message;
    let iter_msgs = "";
    for (let item in ch_closed) {
        iter_msgs = `${iter_msgs}${item.message}`;
    }

    let ch_empty: baml.sync.Channel<baml.sync.ChannelEmpty> = baml.sync.Channel.bounded(1);
    ch_empty.send(baml.sync.ChannelEmpty {
        message: "not-actually-empty",
    });
    let e = ch_empty.try_recv().message;

    let ch_done: baml.sync.Channel<baml.iter.Done> = baml.sync.Channel.bounded(1);
    ch_done.send(baml.iter.Done {});
    let _d = ch_done.recv();

    `${a}/${b}/${iter_msgs}/${e}`
}

test "channel delivers ChannelClosed, ChannelEmpty, and Done payloads intact" {
    assert.equal(
        channel_error_and_done_payload_types(),
        "payload-a/payload-b/payload-c/not-actually-empty",
    )
}
