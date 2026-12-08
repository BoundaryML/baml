#!/usr/bin/env bash
# Temporary (not committed): 200 concurrent fetches x 20 rounds against a
# Python threading HTTP server, plain and under GC stress, several times.
set -u
ulimit -c 0
T=${T:-$(mktemp -d)}
cd "$(dirname "$0")/.."
pkgs=(-p bex2_runtime -p std_core -p std_env -p std_io -p std_sys -p std_process -p std_fs -p std_net -p std_http
      -p std_ws -p std_json -p std_time -p std_random -p std_regex -p std_crypto -p std_csv -p std_toml -p std_yaml
      -p std_glob -p std_archive -p std_sap)
cargo build -q -p baml_cli 2>&1 | tail -2
cargo build -q "${pkgs[@]}" --features bex2_runtime/entry 2>&1 | tail -2
for mode in plain gc; do
  if [ $mode = gc ]; then export BAML_NATIVE_CHECKED=1; fi
  DO_NOT_TRACK=1 ${CARGO_TARGET_DIR:-target}/debug/baml-cli pack --agent-skill-check off --native --file netrepro/fetch200.baml --std-lib-dir ${CARGO_TARGET_DIR:-target}/debug -o netrepro/fetch200-$mode main_test 2>&1 | grep -E "Finished|error" | head -3
done
cat > $T/srv.py <<'PY'
import http.server, socketserver, sys
class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        self.send_response(200); self.send_header("Content-Length", "5"); self.send_header("Connection", "close"); self.end_headers(); self.wfile.write(b"hello")
    def log_message(self, *a): pass
class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True; request_queue_size = 1024
s = S(("127.0.0.1", 0), H); print(s.server_address[1], flush=True); s.serve_forever()
PY
python3 $T/srv.py > $T/srv.port & SRV=$!
sleep 1; PORT=$(head -1 $T/srv.port)
export REPRO_URL="http://127.0.0.1:$PORT/hello"
for mode in plain gc; do
  for i in 1 2 3 4 5 6 7 8; do
    if [ $mode = gc ]; then e="BAML_GC_STRESS=1"; else e="X=1"; fi
    out=$(env $e perl -e 'alarm 300; exec @ARGV' netrepro/fetch200-$mode 2>&1); rc=$?
    echo "$mode run $i: rc=$rc $(echo "$out" | grep -vE '^0$' | tail -2 | tr '\n' ' ' | cut -c1-200)"
  done
done
kill $SRV
