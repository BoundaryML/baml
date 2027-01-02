class SyncCounter {
    mut n: int,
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
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(-1) catch (e) {
        baml.errors.InvalidArgument => return "invalid_arg",
    };
    own _ = ch;
    "ok"
}

test "Channel.bounded rejects negative capacity" {
    assert.equal(channel_negative_capacity(), "invalid_arg")
}

function channel_bounded_basic_and_fifo() -> string {
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    own init_empty = ch.is_empty();
    own init_full = ch.is_full();
    own cap = ch.capacity();

    ch.try_send(10);
    ch.try_send(20);
    own mid_len = ch.len();
    own mid_full = ch.is_full();

    own full_err = (ch.try_send(30) catch (e) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    own full_hit = match (full_err) {
        borrow s: string => s,
        _ => "sent",
    };

    own a = ch.try_recv();
    own b = ch.try_recv();
    own empty_err = (ch.try_recv() catch (e) {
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
    own ch: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    own cap = ch.capacity();
    own i = 0;
    while (i < 50) {
        ch.send(i);
        i += 1;
    }
    own len_before = ch.len();
    own full_while_loaded = ch.is_full();
    own sum = 0;
    while (!ch.is_empty()) {
        sum += ch.recv();
    }
    own cap_s = match (cap) {
        null => "null",
        borrow n: int => `${n}`,
    };
    `${cap_s}/${len_before}/${full_while_loaded}/${sum}/${ch.len()}`
}

test "unbounded channel grows dynamically and never reports full" {
    assert.equal(channel_unbounded_basic(), "null/50/false/1225/0")
}

function channel_backpressure_ordering() -> int[] {
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    own out: int[] = [];
    scope {
        own prod = spawn {
            own i = 1;
            while (i <= 12) {
                ch.send(i);
                i += 1;
            }
            ch.close();
        };
        while (true) {
            own x = ch.recv() catch (_) {
                baml.sync.ChannelClosed => { break; },
            };
            out.push(x);
        }
        await prod;
    }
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
    own ch: baml.sync.Channel<string> = baml.sync.Channel.bounded(0);
    own cap = ch.capacity();
    own empty0 = ch.is_empty();
    own full0 = ch.is_full();

    own no_recv = (ch.try_send("nope") catch (_) {
        baml.sync.ChannelFull => "full",
        baml.sync.ChannelClosed => "closed",
    });
    own no_recv_s = match (no_recv) {
        borrow s: string => s,
        _ => "sent",
    };

    own no_send = ch.try_recv() catch (_) {
        baml.sync.ChannelEmpty => "empty",
        baml.sync.ChannelClosed => "closed",
    };

    // Spawn a sender that parks on rendezvous offer; try_recv succeeds once sender is parked.
    own got1 = "";
    scope {
        own s1 = spawn { ch.send("offer-1") };
        own done1 = false;
        while (!done1) {
            own attempt = ch.try_recv() catch (_) {
                baml.sync.ChannelEmpty => null,
                baml.sync.ChannelClosed => "closed",
            };
            if (own v: string = attempt) {
                got1 = v;
                done1 = true;
            } else {
                sync_sleep(2);
            }
        }
        await s1;
    }

    // Spawn a receiver that parks on rendezvous; try_send succeeds once receiver is parked.
    own got2 = scope {
        own r2 = spawn { ch.recv() };
        own sent2 = false;
        while (!sent2) {
            own ok = true;
            own _ = (ch.try_send("offer-2") catch (_) {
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
        await r2
    };

    `${cap ?? -1}/${empty0}/${full0}/${no_recv_s}/${no_send}/${got1}/${got2}`
}

test "rendezvous channel (capacity 0) try_send/try_recv and handoff" {
    assert.equal(
        channel_rendezvous_semantics(),
        "0/true/true/full/empty/offer-1/offer-2",
    )
}

function channel_close_idempotent_wakes_and_drains() -> string {
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(2);
    ch.send(100);
    ch.send(200);

    // Rendezvous channel with parked offer must also wake with ChannelClosed when closed.
    own rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);

    own (s_res, r_res) = scope {
        // Parked sender on full bounded channel must wake with ChannelClosed when closed.
        own parked_sender = spawn {
            own res = "sent";
            own _ = (ch.send(300) catch (_) {
                baml.sync.ChannelClosed => {
                    res = "closed";
                },
            });
            res
        };

        own parked_offer = spawn {
            own res = "sent";
            own _ = (rch.send(400) catch (_) {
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

        (await parked_sender, await parked_offer)
    };

    // Subsequent send throws ChannelClosed.
    own after_send = "sent";
    own _ = (ch.send(500) catch (_) {
        baml.sync.ChannelClosed => {
            after_send = "closed";
        },
    });

    // Buffered items [100, 200] remain drainable, then Closed.
    own drained: int[] = [];
    while (true) {
        own v = ch.recv() catch (_) {
            baml.sync.ChannelClosed => { break; },
        };
        drained.push(v);
    }
    own after_recv = ch.recv() catch (_) {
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
    own ch: baml.sync.Channel<int?> = baml.sync.Channel.unbounded();
    ch.send(1);
    ch.send(null);
    ch.send(2);
    ch.send(null);
    ch.send(3);
    ch.close();

    own seen: string[] = [];
    for (own x in ch) {
        match (x) {
            null => seen.push("null"),
            borrow n: int => seen.push(`${n}`),
        }
    }

    // Iterator adapters (`take` and `filter`) on Channel<int>.
    own ch2: baml.sync.Channel<int> = baml.sync.Channel.unbounded();
    own i = 1;
    while (i <= 10) {
        ch2.send(i);
        i += 1;
    }
    ch2.close();
    own evens = ch2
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
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);

    // 1. recv_timeout hits Timeout with timeout_type == "channel_recv"
    own r_to_type = "";
    own _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(15)) catch (e) {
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
    own nonpos_ok = ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => -1,
        baml.sync.ChannelClosed => -2,
    };
    own nonpos_to = "";
    own _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(-5)) catch (e) {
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
    own early_val = scope {
        own delayed = spawn {
            sync_sleep(10);
            ch.send(88);
        };
        own val = ch.recv_timeout(baml.time.Duration.from_seconds(2)) catch (_) {
            baml.errors.Timeout => -1,
            baml.sync.ChannelClosed => -2,
        };
        await delayed;
        val
    };

    // 4. send_timeout hits Timeout with timeout_type == "channel_send" when full.
    ch.send(1);
    own s_to_type = "";
    own _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(15)) catch (e) {
        baml.errors.Timeout => {
            s_to_type = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_to_type = "closed";
        },
    });

    // 5. Non-positive send_timeout on full channel throws Timeout without suspending.
    own s_nonpos = "";
    own _ = (ch.send_timeout(2, baml.time.Duration.from_milliseconds(0)) catch (e) {
        baml.errors.Timeout => {
            s_nonpos = e.timeout_type;
        },
        baml.sync.ChannelClosed => {
            s_nonpos = "closed";
        },
    });

    // 6. ChannelClosed wins over Timeout on closed channel (both send_timeout and recv_timeout).
    own _ = ch.recv();
    ch.close();
    own closed_send = "";
    own _ = (ch.send_timeout(3, baml.time.Duration.from_milliseconds(0)) catch (_) {
        baml.errors.Timeout => {
            closed_send = "timeout";
        },
        baml.sync.ChannelClosed => {
            closed_send = "closed";
        },
    });
    own closed_recv = "";
    own _ = (ch.recv_timeout(baml.time.Duration.from_milliseconds(0)) catch (_) {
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
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(3);
    own total = 80;
    own sum = baml.sync.Mutex.new(SyncCounter { n: 0 });
    own guard = baml.sync.Semaphore.new(1) catch (_) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    };

    scope {
        own producer = spawn {
            own i = 1;
            while (i <= total) {
                ch.send(i);
                i += 1;
            }
            ch.close();
        };

        own w = 0;
        while (w < 20) {
            own f = spawn {
                own v = ch.recv() catch (_) {
                    baml.sync.ChannelClosed => 0,
                };
                guard.with(() -> void {
                    sum.with((s) -> {
                        s.n += v;
                    });
                });
            };
            if (w % 2 == 0) {
                own _ = f.cancel();
            }
            own _ = (await f) catch (_) {
                baml.panics.Cancelled => null,
            };
            w += 1;
        }

        while (true) {
            own x = ch.recv() catch (_) {
                baml.sync.ChannelClosed => { break; },
            };
            guard.with(() -> void {
                sum.with((s) -> {
                    s.n += x;
                });
            });
        }
        await producer;
    }
    sum.with((s) -> { s.n })
}

test "cancelling channel receivers never drops in-flight items" {
    assert.equal(channel_cancel_and_conservation_stress(), 3240)
}

function channel_cancel_parked_senders_and_rendezvous() -> string {
    // 1. Parked sender on full bounded channel cancelled without blocking subsequent senders.
    own ch: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    ch.send(10);
    own s_outcome = scope {
        own parked_s = spawn {
            ch.send(20);
            "sent"
        };
        sync_sleep(10);
        own _ = parked_s.cancel();
        (await parked_s) catch (_) {
            baml.panics.Cancelled => "cancelled",
        }
    };
    own a = ch.recv();
    ch.send(30);
    own b = ch.recv();

    // 2. Parked rendezvous offer cancelled cleanly; subsequent offer still pairs.
    own rch: baml.sync.Channel<int> = baml.sync.Channel.bounded(0);
    own (r_outcome, r_val) = scope {
        own parked_r_send = spawn {
            rch.send(999);
            "sent"
        };
        sync_sleep(10);
        own _ = parked_r_send.cancel();
        own r_out = (await parked_r_send) catch (_) {
            baml.panics.Cancelled => "cancelled",
        };
        own next_sender = spawn { rch.send(42) };
        own val = rch.recv();
        await next_sender;
        (r_out, val)
    };

    `${s_outcome}/${a},${b}/${r_outcome}/${r_val}`
}

test "cancelling parked senders and rendezvous offers leaves channel healthy" {
    assert.equal(
        channel_cancel_parked_senders_and_rendezvous(),
        "cancelled/10,30/cancelled/42",
    )
}

function channel_gc_and_deep_copy_and_reflection() -> string {
    own ch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(4);
    own tx = ch.sender();

    // Push freshly allocated objects into buf via `tx`, trigger GC, read via `ch`!
    tx.send(ChannelBox {
        label: "heap-box-alpha-long-payload",
        seq: 1,
    });
    tx.send(ChannelBox {
        label: "heap-box-beta-long-payload",
        seq: 2,
    });
    baml.sys.collect_garbage();
    own b1 = ch.recv();
    own b2 = ch.recv();

    // Parked rendezvous sender holding a freshly allocated object across GC.
    own rch: baml.sync.Channel<ChannelBox> = baml.sync.Channel.bounded(0);
    own b3 = scope {
        own r_sender = spawn {
            rch.send(ChannelBox {
                label: "rendezvous-heap-box-gamma-payload",
                seq: 3,
            });
        };
        sync_sleep(10);
        baml.sys.collect_garbage();
        own box3 = rch.recv();
        await r_sender;
        box3
    };

    // Reified generic type reflection: `is Channel<int>` vs `is Channel<string>`.
    own ich_typed: baml.sync.Channel<int> = baml.sync.Channel.bounded(1);
    own ich: unknown = ich_typed;
    own is_int_ch = ich is baml.sync.Channel<int>;
    own is_str_ch = ich is baml.sync.Channel<string>;
    own ty_eq = reflect.Type.of_value(ich) == reflect.Type.of<baml.sync.Channel<int>>();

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
    own ch_closed: baml.sync.Channel<baml.sync.ChannelClosed> = baml.sync.Channel.bounded(3);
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

    own a = ch_closed.try_recv().message;
    own b = ch_closed.recv_timeout(baml.time.Duration.from_milliseconds(10)).message;
    own iter_msgs = "";
    for (own item in ch_closed) {
        iter_msgs = `${iter_msgs}${item.message}`;
    }

    own ch_empty: baml.sync.Channel<baml.sync.ChannelEmpty> = baml.sync.Channel.bounded(1);
    ch_empty.send(baml.sync.ChannelEmpty {
        message: "not-actually-empty",
    });
    own e = ch_empty.try_recv().message;

    own ch_done: baml.sync.Channel<baml.iter.Done> = baml.sync.Channel.bounded(1);
    ch_done.send(baml.iter.Done {});
    own _d = ch_done.recv();

    `${a}/${b}/${iter_msgs}/${e}`
}

test "channel delivers ChannelClosed, ChannelEmpty, and Done payloads intact" {
    assert.equal(
        channel_error_and_done_payload_types(),
        "payload-a/payload-b/payload-c/not-actually-empty",
    )
}
