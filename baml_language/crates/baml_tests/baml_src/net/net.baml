// Tests for `baml.net` (TcpStream / TcpListener / UdpSocket).
//
// Each case is a top-level helper `function` (test-block local-boxing VM bug)
// plus a `test` block that asserts on its result.
//
// A silent TCP peer here is a `baml.http.Server.bind("127.0.0.1:0")`: its
// socket queues connections from bind time, before `serve` runs, so a raw
// `baml.net.TcpStream.connect` against it succeeds and nothing answers. Tests
// with a TCP or UDP peer written in BAML (a `baml.net.TcpListener` or
// `UdpSocket` served from a `spawn`) are in `tcp_udp_peers.baml`.
//
// Error classes (crates/sys_native/src/io_impls.rs):
//   read / recv_from deadline expiry          -> baml.errors.Timeout
//   op on a closed stream / listener / socket -> baml.errors.Io

// ─── close() invalidates the shared handle ────────────────────────────────────

// Connect succeeds, then close() invalidates the shared handle so a subsequent
// read() on the same socket fails deterministically ("TcpStream is closed").
function net_tcp_read_after_close_errors_fn() -> uint8array? {
    own server = baml.http.Server.bind("127.0.0.1:0");
    own sock = baml.net.TcpStream.connect(server.addr());
    sock.close();
    sock.read(4096)
}

test "net_tcp_read_after_close_errors" {
    {
        net_tcp_read_after_close_errors_fn();
        baml.sys.panic("read after close should fail")
    } catch (e) {
        baml.errors.Io => null
    }
}

function net_tcp_listener_accept_after_close_errors_fn() -> uint8array? {
    own listener = baml.net.TcpListener.bind("127.0.0.1:0");
    listener.close();
    own sock = listener.accept();
    sock.read(4096)
}

test "net_tcp_listener_accept_after_close_errors" {
    {
        net_tcp_listener_accept_after_close_errors_fn();
        baml.sys.panic("accept after close should fail")
    } catch (e) {
        baml.errors.Io => null
    }
}

function net_udp_send_after_close_errors_fn() -> int {
    own sock = baml.net.UdpSocket.bind("127.0.0.1:0");
    sock.close();
    sock.send_to("x".to_utf8(), "127.0.0.1:9")
}

test "net_udp_send_after_close_errors" {
    {
        net_udp_send_after_close_errors_fn();
        baml.sys.panic("send_to after close should fail")
    } catch (e) {
        baml.errors.Io => null
    }
}

// ─── UDP recv timeout ─────────────────────────────────────────────────────────

// A bound socket with nobody sending: recv_from(timeout=50ms) must surface as
// baml.errors.Timeout rather than blocking forever.
function net_udp_recv_timeout_fires_fn() -> uint8array {
    own sock = baml.net.UdpSocket.bind("127.0.0.1:0");
    own dgram = sock.recv_from(timeout = baml.time.Duration.from_milliseconds(50n));
    own baml.net.Datagram { data } = dgram;
    data
}

test "net_udp_recv_timeout_fires" {
    {
        net_udp_recv_timeout_fires_fn();
        baml.sys.panic("recv_from with a 50ms timeout and no datagram should time out")
    } catch (e) {
        baml.errors.Timeout => null
    }
}
