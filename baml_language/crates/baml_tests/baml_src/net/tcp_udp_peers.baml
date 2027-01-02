// `baml.net` TCP and UDP exchanges against a peer written in BAML.
//
// Every TCP peer is a `baml.net.TcpListener` bound to "127.0.0.1:0"; the client
// dials `listener.local_addr()`, so it reaches this listener and no other. The
// peer runs in a `spawn` and the caller awaits it, so a failure on the peer's
// side fails the test rather than being dropped.

// ─── TCP: connect and read ────────────────────────────────────────────────────

// A peer that accepts one connection, writes `payload`, and closes it.
function net_peer_write_once(listener: baml.net.TcpListener, payload: string) -> null {
    own conn = listener.accept();
    conn.write(payload);
    conn.close()
}

// A client reads, through EOF, what the peer wrote before closing.
function net_connect_and_read_fn() -> uint8array {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own data = scope {
        own peer = spawn { net_peer_write_once(listener, "Hello from server!") };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own data = sock.bytes();
        await peer;
        data
    };
    listener.close();
    data
}

test "net_connect_and_read" {
    assert.equal(net_connect_and_read_fn(), b"Hello from server!")
}

// The `timeout` argument of `connect` is a deadline for connecting only: a
// generous one against a live listener connects and reads normally.
function net_connect_timeout_param_accepted_fn() -> uint8array {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own data = scope {
        own peer = spawn { net_peer_write_once(listener, "connected") };
        own sock = baml.net.TcpStream.connect(
            listener.local_addr(),
            timeout = baml.time.Duration.from_seconds(5n),
        );
        own data = sock.bytes();
        await peer;
        data
    };
    listener.close();
    data
}

test "net_connect_timeout_param_accepted" {
    assert.equal(net_connect_timeout_param_accepted_fn(), b"connected")
}

// The address of a listener that has been closed: nothing listens there, so a
// connection to it is refused.
function net_closed_listener_addr() -> string {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own addr = listener.local_addr();
    listener.close();
    addr
}

// Connecting to an address nothing listens on is refused. The OS error code in
// the message differs across platforms, so only the error class is asserted.
function net_connect_failure_fn() -> uint8array? {
    own sock = baml.net.TcpStream.connect(net_closed_listener_addr());
    sock.read(1024)
}

test "net_connect_failure" {
    {
        net_connect_failure_fn();
        baml.sys.panic("connecting to a closed port should fail")
    } catch (e) {
        baml.errors.Io => null
    }
}

// ─── TCP: write ───────────────────────────────────────────────────────────────

// A peer that accepts one connection and returns everything it receives
// before the client closes.
function net_peer_read_to_end(listener: baml.net.TcpListener) -> string {
    own conn = listener.accept();
    own received = conn.text();
    conn.close();
    received
}

class NetWriteOutcome {
    written: int
    received: string
}

// `write` accepts a string and reports every one of its bytes as written; the
// peer sees exactly those bytes.
function net_write_text_fn() -> NetWriteOutcome {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own outcome = scope {
        own peer = spawn { net_peer_read_to_end(listener) };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own written = sock.write("hello");
        sock.close();
        own received = await peer;
        NetWriteOutcome { written: written, received: received }
    };
    listener.close();
    outcome
}

test "net_write_reports_every_byte_written" {
    assert.equal(net_write_text_fn().written, 5)
}

test "net_write_text_reaches_the_peer" {
    assert.equal(net_write_text_fn().received, "hello")
}

// ─── TCP: successive reads ────────────────────────────────────────────────────

// A peer that writes "chunk1", waits for the client to acknowledge it, then
// writes "chunk2" and closes. The acknowledgement guarantees "chunk2" cannot
// arrive before the client has read all of "chunk1".
function net_peer_write_two_chunks(listener: baml.net.TcpListener) -> null {
    own conn = listener.accept();
    conn.write("chunk1");
    own _ = conn.read(1);
    conn.write("chunk2");
    conn.close()
}

// Reads ASCII text from `sock` until exactly `count` bytes have arrived. A
// single read may return fewer bytes than were sent.
function net_read_exactly(sock: baml.net.TcpStream, count: int) -> string {
    own got = "";
    while (got.length() < count) {
        own chunk = sock.read(count - got.length());
        match (chunk) {
            null => baml.sys.panic("EOF before the expected bytes arrived"),
            borrow bytes: uint8array => { got = got + bytes.to_string(); },
        }
    }
    got
}

class NetTwoReads {
    first: string
    second: string
}

// A read returns what has arrived so far rather than waiting to fill its limit,
// and a second read on the same stream is allowed.
function net_multiple_reads_fn() -> NetTwoReads {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own out = scope {
        own peer = spawn { net_peer_write_two_chunks(listener) };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own first = net_read_exactly(sock, 6);
        sock.write("k");
        own second = sock.text();
        await peer;
        NetTwoReads { first: first, second: second }
    };
    listener.close();
    out
}

test "net_multiple_reads_first_chunk" {
    assert.equal(net_multiple_reads_fn().first, "chunk1")
}

test "net_multiple_reads_second_chunk" {
    assert.equal(net_multiple_reads_fn().second, "chunk2")
}

// ─── TCP: cancelling and closing a pending read ───────────────────────────────

// A peer that accepts one connection and holds it open, silent, for 500 ms.
function net_peer_hold_silent(listener: baml.net.TcpListener) -> null {
    own conn = listener.accept();
    baml.sys.sleep(baml.time.Duration.from_milliseconds(500n));
    conn.close()
}

// A read with no data in sight is cancelled through its task's token.
function net_read_is_cancellable_fn() -> string {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own outcome = scope {
        own peer = spawn { net_peer_hold_silent(listener) };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own tok = baml.spawn.CancelToken.new();
        own outcome = scope {
            own read = spawn with tok {
                sock.read(1024)
            };
            own deadline = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
                tok.cancel()
            };
            (await read) catch (e) {
                baml.panics.Cancelled => "cancelled"
            }
        };
        await peer;
        outcome
    };
    listener.close();
    match (outcome) {
        borrow reason: string => reason,
        null => "eof",
        borrow chunk: uint8array => "read",
    }
}

test "net_read_is_cancellable" {
    assert.equal(net_read_is_cancellable_fn(), "cancelled")
}

// Closing the stream while another task is blocked reading it fails that read
// with `Io` instead of leaving it waiting for the peer.
function net_close_cancels_pending_read_fn() -> string {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own outcome = scope {
        own peer = spawn { net_peer_hold_silent(listener) };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own outcome = scope {
            own read = spawn { sock.read(1024) };
            baml.sys.sleep(baml.time.Duration.from_milliseconds(25n));
            sock.close();
            (await read) catch (e) {
                baml.errors.Io => "closed"
            }
        };
        await peer;
        outcome
    };
    listener.close();
    match (outcome) {
        borrow reason: string => reason,
        null => "eof",
        borrow chunk: uint8array => "read",
    }
}

test "net_close_cancels_pending_read" {
    assert.equal(net_close_cancels_pending_read_fn(), "closed")
}

// A read that completes before its token is cancelled keeps its data.
function net_read_completes_before_cancellation_fn() -> uint8array {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own chunk = scope {
        own peer = spawn { net_peer_write_once(listener, "prompt") };
        own sock = baml.net.TcpStream.connect(listener.local_addr());
        own tok = baml.spawn.CancelToken.new();
        own chunk = scope {
            own read = spawn with tok {
                sock.bytes()
            };
            own deadline = spawn {
                baml.sys.sleep(baml.time.Duration.from_seconds(5n));
                tok.cancel()
            };
            own chunk = await read;
            deadline.cancel();
            chunk
        };
        await peer;
        chunk
    };
    listener.close();
    chunk
}

test "net_read_completes_before_cancellation" {
    assert.equal(net_read_completes_before_cancellation_fn(), b"prompt")
}

// ─── UDP ──────────────────────────────────────────────────────────────────────

// A peer that receives one datagram and answers its sender with "pong", or
// with "unexpected" if the datagram was not "ping".
function net_udp_pong_once(peer: baml.net.UdpSocket) -> null {
    own dgram = peer.recv_from(timeout = baml.time.Duration.from_seconds(5n));
    own reply = if (dgram.data == b"ping") { "pong" } else { "unexpected" };
    peer.send_to(reply.to_utf8(), dgram.addr);
    null
}

// A datagram sent to a peer is answered to the sending socket's address.
function net_udp_send_recv_fn() -> uint8array {
    own peer = baml.net.UdpSocket.bind("127.0.0.1:0");
    own dgram = scope {
        own responder = spawn { net_udp_pong_once(peer) };
        own sock = baml.net.UdpSocket.bind("127.0.0.1:0");
        sock.send_to("ping".to_utf8(), peer.local_addr());
        own dgram = sock.recv_from();
        await responder;
        sock.close();
        dgram
    };
    peer.close();
    own baml.net.Datagram { data } = dgram;
    data
}

test "net_udp_send_recv" {
    assert.equal(net_udp_send_recv_fn(), b"pong")
}

// A generous send and receive timeout does not interfere with a prompt reply.
function net_udp_recv_succeeds_within_timeout_fn() -> uint8array {
    own peer = baml.net.UdpSocket.bind("127.0.0.1:0");
    own dgram = scope {
        own responder = spawn { net_udp_pong_once(peer) };
        own sock = baml.net.UdpSocket.bind("127.0.0.1:0");
        sock.send_to("ping".to_utf8(), peer.local_addr(), timeout = baml.time.Duration.from_seconds(5n));
        own dgram = sock.recv_from(timeout = baml.time.Duration.from_seconds(5n));
        await responder;
        sock.close();
        dgram
    };
    peer.close();
    own baml.net.Datagram { data } = dgram;
    data
}

test "net_udp_recv_succeeds_within_timeout" {
    assert.equal(net_udp_recv_succeeds_within_timeout_fn(), b"pong")
}

// A socket can send a datagram to its own address and receive it.
function net_udp_socket_receives_from_its_own_address_fn() -> uint8array {
    own sock = baml.net.UdpSocket.bind("127.0.0.1:0");
    sock.send_to("ping".to_utf8(), sock.local_addr());
    own datagram = sock.recv_from(timeout = baml.time.Duration.from_seconds(5n));
    sock.close();
    own baml.net.Datagram { data } = datagram;
    data
}

test "net_udp_socket_receives_from_its_own_address" {
    assert.equal(net_udp_socket_receives_from_its_own_address_fn(), b"ping")
}

// ─── TCP listener ─────────────────────────────────────────────────────────────

// The listener accepts the connection a spawned client makes and reads what
// that client wrote.
function net_listener_accepts_a_connection_fn() -> uint8array {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    own addr = listener.local_addr();
    own data = scope {
        own client = spawn {
            own sock = baml.net.TcpStream.connect(addr);
            sock.write("accepted");
            sock.close()
        };
        own conn = listener.accept();
        own data = conn.bytes();
        await client;
        conn.close();
        data
    };
    listener.close();
    data
}

test "net_listener_accepts_a_connection" {
    assert.equal(net_listener_accepts_a_connection_fn(), b"accepted")
}
