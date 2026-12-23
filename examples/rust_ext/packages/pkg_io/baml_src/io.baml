class IoError {
    message: string,
}

class KvRecord {
    key: string,
    value: string,
    checksum: string,
}

rust class FileStore {
    rust function open_temp(prefix: string) -> FileStore throws IoError

    //rust:async
    rust function write_record(self, record: KvRecord) -> int throws IoError

    //rust:async
    rust function read_record(self, key: string) -> KvRecord throws IoError
}

rust class EchoServer {
    //rust:async
    rust function start(prefix: string) -> EchoServer throws IoError

    rust function port(self) -> int

    //rust:async
    rust function roundtrip(self, message: string) -> string throws IoError
}

function main(message: string = "ping-from-baml") -> string {
    let store = FileStore.open_temp("baml-io-demo") catch (e) {
        IoError => {
            return "store error: " + e.message;
        },
    };
    let rec = KvRecord {
        key: "greeting",
        value: message,
        checksum: "demo",
    };
    let bytes = store.write_record(rec) catch (e) {
        IoError => {
            return "write error: " + e.message;
        },
    };
    let loaded = store.read_record("greeting") catch (e) {
        IoError => {
            return "read error: " + e.message;
        },
    };

    let srv = EchoServer.start("echo") catch (e) {
        IoError => {
            return "server error: " + e.message;
        },
    };
    let reply = srv.roundtrip(loaded.value) catch (e) {
        IoError => {
            return "tcp error: " + e.message;
        },
    };

    "bytes=" + bytes.to_string() + " port=" + srv.port().to_string() + " reply=" + reply
}

test "pkg_io performs async file JSON I/O and TCP loopback roundtrip" {
    let store = FileStore.open_temp("baml-io-test") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };

    let written = store.write_record(KvRecord {
        key: "release",
        value: "v2.1.0",
        checksum: "abc123",
    }) catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.is_true(written > 0);

    let loaded = store.read_record("release") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.equal(loaded.key, "release");
    assert.equal(loaded.value, "v2.1.0");
    assert.equal(loaded.checksum, "abc123");

    let srv = EchoServer.start("srv") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.is_true(srv.port() > 0);

    let reply = srv.roundtrip("hello-tcp") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.equal(reply, "srv:hello-tcp");
}
