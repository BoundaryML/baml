// What a media value keeps, fetches again and hands out, with one task and with
// several. The content comes from a local server whose n-th answer is `v<n>`.

class MediaServer {
    hits: baml.sync.Mutex<int>,
    /// Told when the first request has arrived.
    arrived: baml.sync.Channel<int>,
    /// The first request is answered once this holds a value.
    open: baml.sync.Channel<int>,
    /// Requests from the second on are answered with this status.
    later_status: int,

    function hit_count(self) -> int {
        self.hits.with((g) -> {
        g
        })
    }

    function answer(self) -> baml.http.Response {
        own hit = self.hits.with((g) -> {
            g += 1;
            g
        });
        if (hit == 1) {
            self.arrived.send(hit);
            self.open.recv();
            return baml.http.Response.new(200, { }, "v1".to_utf8());
        }
        baml.http.Response.new(self.later_status, { }, `v${hit}`.to_utf8())
    }
}

function media_server(later_status: int) -> MediaServer {
    MediaServer {
        hits: baml.sync.Mutex.new(0),
        arrived: baml.sync.Channel.unbounded(),
        open: baml.sync.Channel.unbounded(),
        later_status: later_status,
    }
}

/// Runs `body` with an image whose URL is answered by `state`.
function with_served_image<R, E>(state: MediaServer, body: (own image) -> R throws E) -> R {
    own server = baml.http.Server.bind("127.0.0.1:0");
    scope {
        own serving = spawn {
            server.serve((req: baml.http.ServerRequest) -> baml.http.Response {
                state.answer() catch (_) {
                    baml.sync.ChannelClosed => baml.http.Response.new(500, { }, "closed".to_utf8()),
                }
            })
        };
        defer { serving.cancel(); }
        body(image.from_url("http://" + server.addr() + "/picture.png", "image/png"))
    }
}

test "content is fetched once and kept" {
    own state = media_server(200);
    state.open.send(1);
    with_served_image(state, (own img: image) -> void {
        assert.equal(string.from_utf8(img.bytes()), "v1");
        assert.equal(img.base64(), "v1".to_utf8().to_base64());
        assert.equal(string.from_utf8(img.bytes()), "v1");
    });
    assert.equal(state.hit_count(), 1);
}

test "each call to bytes returns its own copy" {
    own state = media_server(200);
    state.open.send(1);
    with_served_image(state, (own img: image) -> void {
        own first = img.bytes();
        first[0] = 120;
        own second = img.bytes();
        assert.equal(string.from_utf8(second), "v1");
        second[0] = 120;
        assert.equal(string.from_utf8(img.bytes()), "v1");
    });
}

test "refresh replaces the bytes and the base64 text" {
    own state = media_server(200);
    state.open.send(1);
    with_served_image(state, (own img: image) -> void {
        assert.equal(img.base64(), "v1".to_utf8().to_base64());
        img.refresh();
        assert.equal(string.from_utf8(img.bytes()), "v2");
        assert.equal(img.base64(), "v2".to_utf8().to_base64());
        img.refresh();
        assert.equal(string.from_utf8(img.bytes()), "v3");
    });
    assert.equal(state.hit_count(), 3);
}

test "a refresh that fails keeps the old content" {
    own state = media_server(500);
    state.open.send(1);
    with_served_image(state, (own img: image) -> void {
        assert.equal(string.from_utf8(img.bytes()), "v1");
        own failed = {
            img.refresh();
            false
        } catch (e) {
            baml.errors.Io => true
        };
        assert.is_true(failed);
        assert.equal(string.from_utf8(img.bytes()), "v1");
    });
}

test "a fetch that ends after a refresh does not bring the old content back" {
    // Under ownership, `image.bytes(mut self)` and `image.refresh(mut self)` both
    // require exclusive mutable access, so concurrent unsynchronized mutation of
    // the same `image` across tasks is rejected at compile time.
    own rejected = {
        own _ = reflect.Package.compile({ "main.baml": `
            function race(own img: image) -> string {
                scope {
                    own slow = spawn |mut img| { string.from_utf8(img.bytes()) };
                    img.refresh();
                    await slow
                }
            }
        ` });
        false
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics.some((d) -> bool {
            d.message.includes("is lent to a task until the `scope` ends")
        }),
        _ => false,
    };
    assert.is_true(rejected);
}

test "tasks that read and refresh one value at once always see whole content" {
    own state = media_server(200);
    state.open.send(1);
    with_served_image(state, (own img: image) -> void {
        own shared = baml.sync.Mutex.new(own img);
        scope {
            own readers: baml.future.Future<bool, unknown>[] = [];
            for (own n = 0; n < 20; n += 1) {
                own h = shared.clone();
                readers.push(spawn |own h| {
                    h.with((g) -> {
                    if (n % 5 == 0) {
                        g.refresh();
                    }
                    own text = string.from_utf8(g.bytes());
                    text.starts_with("v") && text.length() >= 2
                    })
                });
            }
            for (own reader in readers) {
                assert.is_true(await reader);
            }
        }
    });
}
