#![allow(
    unsafe_code,
    clippy::cast_possible_truncation,
    clippy::items_after_statements
)]

extern crate bex2_runtime;

use std::{
    future::Future,
    net::SocketAddr,
    ptr,
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use bex2_abi::{OSWorker, Runtime};
use bex2_async_io::{
    AsyncTcpListener, AsyncTcpStream, AsyncUdpSocket, BexHyperExecutor, BexHyperTimer, TlsStream,
    sleep, spawn_native, timeout,
};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_scheduler::BexScheduler;
use bex2_scheduler_test_support::{RustRootTask, task_sleep_ns};
use bytes::Bytes;
use futures::channel::oneshot;
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::{body::Incoming, service::service_fn};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use rustls_pki_types::ServerName;

const TEST_CA_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBczCCARqgAwIBAgIUJAdJRAqrXGAa3I7HDs5+ocwAbbgwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAXMRUwEwYDVQQDDAxCZXgyIFRlc3QgQ0EwWTATBgcqhkjOPQIB\n\
BggqhkjOPQMBBwNCAAQ7oc2TDXhyBhXS21NI/ogIiDVCi6UQedYHV9QQNyFo2/TA\n\
Eh4rrgp83OSIImd8xbfaWxI65/uDCWFtgWDhCH2Ao0IwQDAdBgNVHQ4EFgQUvWfv\n\
QTNLbgSIhLbyOjUv1BK2DqswDwYDVR0TAQH/BAUwAwEB/zAOBgNVHQ8BAf8EBAMC\n\
AQYwCgYIKoZIzj0EAwIDRwAwRAIgGISEluzQTIDCtGaCNBOcdzuPIgXFuq5WfcF2\n\
HPwoGz4CIGNltnXdvgNg5iEV8hKCxwRxYOYpmq0TBqkDJ7TQaHkR\n\
-----END CERTIFICATE-----\n";

const TEST_LEAF_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBgDCCASagAwIBAgIUUD8G5pQq26RarFcZTiEWQNm4N4AwCgYIKoZIzj0EAwIw\n\
FzEVMBMGA1UEAwwMQmV4MiBUZXN0IENBMCAXDTIwMDEwMTAwMDAwMFoYDzIxMjAw\n\
MTAxMDAwMDAwWjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwWTATBgcqhkjOPQIBBggq\n\
hkjOPQMBBwNCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0XJ+GE2IsGud30OukgIn/\n\
nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3o1EwTzAMBgNVHRMBAf8EAjAAMA4G\n\
A1UdDwEB/wQEAwIHgDATBgNVHSUEDDAKBggrBgEFBQcDATAaBgNVHREEEzARggls\n\
b2NhbGhvc3SHBH8AAAEwCgYIKoZIzj0EAwIDSAAwRQIgSsIx2WWailIcH+omQNKf\n\
mEUvEJgBk1rfLe+J0DR3ZYoCIQCgQGBIqkCD+r8w5VP4nWGLGp0TAjOi0OCq6fi8\n\
8p5VwA==\n\
-----END CERTIFICATE-----\n";

const TEST_LEAF_KEY_PEM: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgLOeiCPn5XT/HUgct\n\
JT/fPR6CiYaD7c9JszOrQ9SQ7OShRANCAARY+fP8OXYnuHxdJKHzpyjIMVO+z0n0\n\
XJ+GE2IsGud30OukgIn/nWwpGR0zdMrbcGtpHl5skcBiOlXKk13FLVt3\n\
-----END PRIVATE KEY-----\n";

/// Lets the root task exit when dropped, so that a future that panics ends the
/// test instead of leaving the root task waiting forever.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn block_on_bex_scheduler<F, T>(workers: usize, fut: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let done = Arc::new((Mutex::new(None::<T>), Condvar::new()));
    let done_bg = Arc::clone(&done);
    let stop_root = Arc::new(AtomicBool::new(false));
    let stop_root_bg = Arc::clone(&stop_root);

    let _ = bex2_netpoll::BexNetPoller::global();

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), workers);
    let mut main_worker = OSWorker::new(Arc::clone(&rt));

    let _handle = sched.spawn_native_future(async move {
        let _stop = StopOnDrop(stop_root_bg);
        let val = fut.await;
        {
            let (lock, cv) = &*done_bg;
            *lock.lock().unwrap() = Some(val);
            cv.notify_all();
        }
    });

    static STOP_FLAG_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    STOP_FLAG_PTR.store(Arc::as_ptr(&stop_root) as usize, Ordering::Release);

    unsafe extern "C" fn wait_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let flag = unsafe { &*(STOP_FLAG_PTR.load(Ordering::Acquire) as *const AtomicBool) };
        while !flag.load(Ordering::Acquire) {
            worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
        }
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        worker
    }

    let _ = unsafe { sched.run_rust_root_task(&mut main_worker, wait_root, ptr::null(), 0) };

    let (lock, _) = &*done;
    lock.lock()
        .unwrap()
        .take()
        .expect("the test future panicked")
}

static TEST_HARNESS_LOCK: Mutex<()> = Mutex::new(());

fn run_on_scheduler<F, T>(workers: usize, fut: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    // A failed test poisons the lock; the others can still run.
    let _guard = TEST_HARNESS_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    block_on_bex_scheduler(workers, fut)
}

fn load_test_tls_configs(alpn: &[&[u8]]) -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut ca_reader = std::io::Cursor::new(TEST_CA_CERT_PEM.as_bytes());
    let ca_certs: Vec<_> = rustls_pemfile::certs(&mut ca_reader)
        .collect::<Result<_, _>>()
        .expect("parse test CA PEM");
    let mut leaf_reader = std::io::Cursor::new(TEST_LEAF_CERT_PEM.as_bytes());
    let leaf_certs: Vec<_> = rustls_pemfile::certs(&mut leaf_reader)
        .collect::<Result<_, _>>()
        .expect("parse test leaf PEM");
    let mut key_reader = std::io::Cursor::new(TEST_LEAF_KEY_PEM.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .expect("parse test key PEM")
        .expect("missing test key");

    let mut server_cfg = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("server TLS versions")
        .with_no_client_auth()
        .with_single_cert(leaf_certs, key)
        .expect("server TLS cert");
    server_cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();

    let mut roots = RootCertStore::empty();
    for cert in &ca_certs {
        roots.add(cert.clone()).expect("add test root CA cert");
    }
    let mut client_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("client TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();

    (Arc::new(server_cfg), Arc::new(client_cfg))
}

#[test]
fn torture_full_duplex_tcp_backpressure_zero_deadlock() {
    run_on_scheduler(4, async {
        const TOTAL_BYTES: usize = 1024 * 1024;

        let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let (server_done_tx, server_done_rx) = oneshot::channel();

        let _srv = spawn_native(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let _ = stream.set_send_buffer_size(16 * 1024);
            let _ = stream.set_recv_buffer_size(16 * 1024);

            let (r, w) = stream.split();
            let (rd_tx, rd_rx) = oneshot::channel();

            let _sw = spawn_native(async move {
                let mut chunk = [0u8; 4096];
                let mut sent = 0usize;
                while sent < TOTAL_BYTES {
                    for (i, b) in chunk.iter_mut().enumerate() {
                        *b = ((sent + i) as u8) ^ 0xA5;
                    }
                    let n = (TOTAL_BYTES - sent).min(chunk.len());
                    w.write_all(&chunk[..n]).await.unwrap();
                    sent += n;
                }
                let _ = w.shutdown();
            });

            let _sr = spawn_native(async move {
                let mut buf = [0u8; 3001];
                let mut recvd = 0usize;
                while recvd < TOTAL_BYTES {
                    let n = r.read(&mut buf).await.unwrap();
                    assert!(n > 0, "unexpected EOF on server read at {recvd}");
                    for &b in &buf[..n] {
                        assert_eq!(b, (recvd as u8) ^ 0x5A, "corrupt byte at {recvd}");
                        recvd += 1;
                    }
                }
                let _ = rd_tx.send(recvd);
            });

            let recvd = rd_rx.await.unwrap();
            let _ = server_done_tx.send(recvd);
        });

        let client = AsyncTcpStream::connect_addr(addr).await.unwrap();
        let _ = client.set_send_buffer_size(16 * 1024);
        let _ = client.set_recv_buffer_size(16 * 1024);

        let (cr, cw) = client.split();
        let (crd_tx, crd_rx) = oneshot::channel();
        let (cwr_tx, cwr_rx) = oneshot::channel();

        let _cw = spawn_native(async move {
            let mut chunk = [0u8; 4096];
            let mut sent = 0usize;
            while sent < TOTAL_BYTES {
                for (i, b) in chunk.iter_mut().enumerate() {
                    *b = ((sent + i) as u8) ^ 0x5A;
                }
                let n = (TOTAL_BYTES - sent).min(chunk.len());
                cw.write_all(&chunk[..n]).await.unwrap();
                sent += n;
            }
            let _ = cw.shutdown();
            let _ = cwr_tx.send(sent);
        });

        let _cr = spawn_native(async move {
            let mut buf = [0u8; 2999];
            let mut recvd = 0usize;
            while recvd < TOTAL_BYTES {
                let n = cr.read(&mut buf).await.unwrap();
                assert!(n > 0, "unexpected EOF on client read at {recvd}");
                for &b in &buf[..n] {
                    assert_eq!(b, (recvd as u8) ^ 0xA5, "corrupt byte at {recvd}");
                    recvd += 1;
                }
            }
            let _ = crd_tx.send(recvd);
        });

        assert_eq!(cwr_rx.await.unwrap(), TOTAL_BYTES);
        assert_eq!(crd_rx.await.unwrap(), TOTAL_BYTES);
        assert_eq!(server_done_rx.await.unwrap(), TOTAL_BYTES);
    });
}

#[test]
fn end_to_end_hyper_http1_and_http2_on_bex2_scheduler() {
    run_on_scheduler(4, async {
        let h1_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let h1_addr = h1_listener.local_addr().unwrap();

        let _h1_srv = spawn_native(async move {
            let (stream, _) = h1_listener.accept().await.unwrap();
            let svc = service_fn(|req: Request<Incoming>| async move {
                let path = req.uri().path().to_owned();
                let body = req.into_body().collect().await.unwrap().to_bytes();
                let reply = format!("h1:{path}:{}", String::from_utf8_lossy(&body));
                Ok::<_, hyper::Error>(Response::new(Full::new(Bytes::from(reply))))
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(BexHyperTimer::new())
                .serve_connection(stream, svc)
                .await;
        });

        let h1_stream = AsyncTcpStream::connect_addr(h1_addr).await.unwrap();
        let (mut h1_sender, h1_conn) = hyper::client::conn::http1::handshake(h1_stream)
            .await
            .unwrap();
        let _h1_driver = spawn_native(async move {
            let _ = h1_conn.await;
        });

        for i in 0..4 {
            let req = Request::builder()
                .method("POST")
                .uri(format!("/ping/{i}"))
                .header("host", "localhost")
                .body(Full::new(Bytes::from(format!("msg-{i}"))))
                .unwrap();
            // An HTTP/1 connection takes one request at a time: hyper cancels one
            // sent before the connection task is done with the last response.
            h1_sender.ready().await.unwrap();
            let resp = h1_sender.send_request(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&body[..], format!("h1:/ping/{i}:msg-{i}").as_bytes());
        }
        drop(h1_sender);

        let h2_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let h2_addr = h2_listener.local_addr().unwrap();

        let _h2_srv = spawn_native(async move {
            let (stream, _) = h2_listener.accept().await.unwrap();
            let svc = service_fn(|req: Request<Incoming>| async move {
                let path = req.uri().path().to_owned();
                let body = req.into_body().collect().await.unwrap().to_bytes();
                let reply = format!("h2:{path}:{}", String::from_utf8_lossy(&body));
                Ok::<_, hyper::Error>(Response::new(Full::new(Bytes::from(reply))))
            });
            let _ = hyper::server::conn::http2::Builder::new(BexHyperExecutor::new())
                .timer(BexHyperTimer::new())
                .serve_connection(stream, svc)
                .await;
        });

        let h2_stream = AsyncTcpStream::connect_addr(h2_addr).await.unwrap();
        let (h2_sender, h2_conn) =
            hyper::client::conn::http2::Builder::new(BexHyperExecutor::new())
                .timer(BexHyperTimer::new())
                .handshake(h2_stream)
                .await
                .unwrap();
        let _h2_driver = spawn_native(async move {
            let _ = h2_conn.await;
        });

        let mut receivers = Vec::new();
        for i in 0..16usize {
            let mut sender = h2_sender.clone();
            let (tx, rx) = oneshot::channel();
            let _req_task = spawn_native(async move {
                let req = Request::builder()
                    .method("POST")
                    .uri(format!("http://localhost/h2/{i}"))
                    .body(Full::new(Bytes::from(format!("payload-{i}"))))
                    .unwrap();
                let resp = sender.send_request(req).await.unwrap();
                assert_eq!(resp.status(), StatusCode::OK);
                let body = resp.into_body().collect().await.unwrap().to_bytes();
                let _ = tx.send((i, body));
            });
            receivers.push(rx);
        }

        for rx in receivers {
            let (i, body) = rx.await.unwrap();
            assert_eq!(&body[..], format!("h2:/h2/{i}:payload-{i}").as_bytes());
        }
    });
}

#[test]
fn tls_stream_sans_io_handshake_transfer_and_https_h2() {
    run_on_scheduler(4, async {
        let (server_cfg, client_cfg) = load_test_tls_configs(&[b"h2"]);
        let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let (srv_done_tx, srv_done_rx) = oneshot::channel();
        let srv_cfg_a = Arc::clone(&server_cfg);
        let _srv = spawn_native(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = TlsStream::accept(tcp, srv_cfg_a).await.unwrap();
            assert_eq!(tls.alpn_protocol(), Some(&b"h2"[..]));

            let mut total = 0usize;
            let mut buf = [0u8; 8192];
            while total < 256 * 1024 {
                let n = tls.read(&mut buf).await.unwrap();
                assert!(n > 0, "unexpected TLS EOF at {total}");
                for b in &mut buf[..n] {
                    *b = !*b;
                }
                tls.write_all(&buf[..n]).await.unwrap();
                total += n;
            }
            tls.shutdown().await.unwrap();
            let _ = srv_done_tx.send(total);
        });

        let tcp = AsyncTcpStream::connect_addr(addr).await.unwrap();
        let server_name = ServerName::try_from("localhost".to_owned()).unwrap();
        let mut tls = TlsStream::connect(tcp, server_name, Arc::clone(&client_cfg))
            .await
            .unwrap();
        assert_eq!(tls.alpn_protocol(), Some(&b"h2"[..]));

        let mut sent = 0usize;
        let mut chunk = [0u8; 8192];
        let mut recv = [0u8; 8192];
        while sent < 256 * 1024 {
            for (i, b) in chunk.iter_mut().enumerate() {
                *b = ((sent + i) & 0xFF) as u8;
            }
            tls.write_all(&chunk).await.unwrap();
            let mut got = 0usize;
            while got < chunk.len() {
                let n = tls.read(&mut recv[got..]).await.unwrap();
                assert!(n > 0);
                got += n;
            }
            for i in 0..chunk.len() {
                assert_eq!(recv[i], !chunk[i]);
            }
            sent += chunk.len();
        }
        let eof = tls.read(&mut recv).await.unwrap();
        assert_eq!(eof, 0);
        assert_eq!(srv_done_rx.await.unwrap(), 256 * 1024);

        let https_listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let https_addr = https_listener.local_addr().unwrap();
        let _https_srv = spawn_native(async move {
            let (tcp, _) = https_listener.accept().await.unwrap();
            let tls = TlsStream::accept(tcp, server_cfg).await.unwrap();
            let svc = service_fn(|_req: Request<Incoming>| async move {
                Ok::<_, hyper::Error>(Response::new(Full::new(Bytes::from_static(
                    b"hello-over-https-h2",
                ))))
            });
            let _ = hyper::server::conn::http2::Builder::new(BexHyperExecutor::new())
                .timer(BexHyperTimer::new())
                .serve_connection(tls, svc)
                .await;
        });

        let https_tcp = AsyncTcpStream::connect_addr(https_addr).await.unwrap();
        let https_tls = TlsStream::connect(
            https_tcp,
            ServerName::try_from("localhost".to_owned()).unwrap(),
            client_cfg,
        )
        .await
        .unwrap();
        let (mut sender, conn) = hyper::client::conn::http2::Builder::new(BexHyperExecutor::new())
            .timer(BexHyperTimer::new())
            .handshake(https_tls)
            .await
            .unwrap();
        let _driver = spawn_native(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .uri("https://localhost/secure")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"hello-over-https-h2");
    });
}

/// `BexHyperTimer` (`baml_rt_arm_native_timer_cancellable`) on `BexScheduler`.
#[test]
fn udp_loopback_and_native_timer_sleep_timeout() {
    run_on_scheduler(2, async {
        // 1. Zero-Tokio `sleep` backed by `baml_rt_arm_native_timer_cancellable`.
        let t0 = Instant::now();
        sleep(Duration::from_millis(20)).await;
        assert!(
            t0.elapsed() >= Duration::from_millis(15),
            "sleep returned too early: {:?}",
            t0.elapsed()
        );

        let res = timeout(Duration::from_millis(15), std::future::pending::<()>()).await;
        assert!(res.is_err());

        let recv_sock = AsyncUdpSocket::bind("127.0.0.1:0").await.unwrap();
        let send_sock = AsyncUdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target: SocketAddr = recv_sock.local_addr().unwrap();

        let sent = send_sock.send_to(b"udp-bex2-ping", target).await.unwrap();
        assert_eq!(sent, 13);

        let mut buf = [0u8; 64];
        let (n, from) = timeout(Duration::from_secs(2), recv_sock.recv_from(&mut buf))
            .await
            .expect("udp recv timed out")
            .unwrap();
        assert_eq!(&buf[..n], b"udp-bex2-ping");
        assert_eq!(from, send_sock.local_addr().unwrap());
    });
}

#[test]
fn nb81_tls_handshake_pending_both_directions_does_not_busy_spin() {
    use std::{
        io,
        pin::Pin,
        sync::atomic::AtomicUsize,
        task::{Context, Poll, Waker},
    };

    use hyper::rt::{Read as HyperRead, ReadBufCursor, Write as HyperWrite};

    struct AlwaysPendingIo {
        read_polls: Arc<AtomicUsize>,
        write_polls: Arc<AtomicUsize>,
    }

    impl HyperRead for AlwaysPendingIo {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: ReadBufCursor<'_>,
        ) -> Poll<Result<(), io::Error>> {
            self.read_polls.fetch_add(1, Ordering::SeqCst);
            Poll::Pending
        }
    }

    impl HyperWrite for AlwaysPendingIo {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<Result<usize, io::Error>> {
            self.write_polls.fetch_add(1, Ordering::SeqCst);
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
            Poll::Pending
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), io::Error>> {
            Poll::Pending
        }
    }

    let (_server_cfg, client_cfg) = load_test_tls_configs(&[b"http/1.1"]);
    let read_polls = Arc::new(AtomicUsize::new(0));
    let write_polls = Arc::new(AtomicUsize::new(0));
    let io = AlwaysPendingIo {
        read_polls: Arc::clone(&read_polls),
        write_polls: Arc::clone(&write_polls),
    };

    let mut fut = Box::pin(TlsStream::connect(
        io,
        ServerName::try_from("localhost".to_owned()).unwrap(),
        client_cfg,
    ));
    let mut cx = Context::from_waker(Waker::noop());

    assert!(
        fut.as_mut().poll(&mut cx).is_pending(),
        "handshake must yield Pending when both read and write are Pending"
    );
    assert!(
        write_polls.load(Ordering::SeqCst) <= 2 && read_polls.load(Ordering::SeqCst) <= 2,
        "poll_handshake must not busy-spin (writes={}, reads={})",
        write_polls.load(Ordering::SeqCst),
        read_polls.load(Ordering::SeqCst),
    );
}

#[test]
fn nb60_bex_sleep_drop_cancels_timer_on_scheduler() {
    use std::task::{Context, Waker};

    let start = Instant::now();
    run_on_scheduler(2, async {
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..128 {
            let mut s = Box::pin(sleep(Duration::from_secs(60)));
            assert!(s.as_mut().poll(&mut cx).is_pending());
            drop(s);
        }
    });
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "dropped 60s sleeps must cancel cleanly without stalling shutdown"
    );
}

#[test]
fn nb75_spawn_native_blocking_panic_caught_cleanly_without_abort() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let panic_dropped = Arc::new(AtomicBool::new(false));
    let panic_dropped_bg = Arc::clone(&panic_dropped);
    let survivor_ran = Arc::new(AtomicBool::new(false));
    let survivor_bg = Arc::clone(&survivor_ran);

    run_on_scheduler(1, async move {
        let _panicking = spawn_native(async move {
            let _guard = DropFlag(panic_dropped_bg);
            let _: i32 = bex2_blocking::spawn_blocking(|| -> i32 {
                panic!("intentional spawn_blocking panic inside spawn_native");
            })
            .await;
        });

        let panic_deadline = Instant::now() + Duration::from_secs(3);
        while !panic_dropped.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < panic_deadline,
                "panicking spawn_native task did not unwind and drop"
            );
            sleep(Duration::from_millis(2)).await;
        }

        let _healthy = spawn_native(async move {
            let v = bex2_blocking::spawn_blocking(|| 40_i32 + 2).await;
            assert_eq!(v, 42);
            survivor_bg.store(true, Ordering::SeqCst);
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !survivor_ran.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < deadline,
                "follow-up spawn_native + spawn_blocking did not complete after panic"
            );
            sleep(Duration::from_millis(2)).await;
        }
    });
}

#[test]
fn an_address_that_never_answers_does_not_use_up_the_connect_limit() {
    let connect = |addrs: &[&str], limit: Duration| {
        let addrs: Vec<SocketAddr> = addrs.iter().map(|a| a.parse().unwrap()).collect();
        run_on_scheduler(1, async move {
            let start = Instant::now();
            let connected = AsyncTcpStream::connect_any(addrs, Some(limit), |addr| async move {
                if addr.port() == 1 {
                    std::future::pending::<()>().await;
                }
                Ok(addr)
            })
            .await;
            (
                connected.map(|a| a.port()).map_err(|e| e.kind()),
                start.elapsed(),
            )
        })
    };

    let (port, elapsed) = connect(&["[::1]:1", "127.0.0.1:2"], Duration::from_secs(10));
    assert_eq!(port, Ok(2));
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");

    let (port, elapsed) = connect(&["127.0.0.1:1", "127.0.0.2:2"], Duration::from_millis(600));
    assert_eq!(port, Ok(2));
    assert!(elapsed >= Duration::from_millis(300), "{elapsed:?}");

    let (port, _) = connect(&["127.0.0.1:1"], Duration::from_millis(100));
    assert_eq!(port, Err(std::io::ErrorKind::TimedOut));
}

/// On Windows this connect stays pending for a while before it is refused.
#[test]
fn a_pending_connect_is_not_reported_as_connected() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let result = run_on_scheduler(1, async move {
        AsyncTcpStream::connect_addr(closed)
            .await
            .map(drop)
            .map_err(|e| e.kind())
    });
    assert_eq!(result, Err(std::io::ErrorKind::ConnectionRefused));
}

/// On Windows, asking a socket about its connect can block the thread for a tick of the
/// system clock, which is 15.6 ms.
#[test]
fn connects_do_not_block_their_thread() {
    const COUNT: usize = 500;
    let took = run_on_scheduler(1, async {
        let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _server = spawn_native(async move {
            for _ in 0..COUNT {
                drop(listener.accept().await.unwrap());
            }
        });
        let mut took = Vec::new();
        for _ in 0..COUNT {
            let start = Instant::now();
            let stream = AsyncTcpStream::connect_addr(addr).await.unwrap();
            took.push(start.elapsed());
            drop(stream);
        }
        took
    });
    let slow = took
        .iter()
        .filter(|took| **took > Duration::from_millis(5))
        .count();
    assert!(slow < COUNT / 20, "{slow} of {COUNT} connects were slow");
}

#[test]
fn readable_reports_data_that_came_after_the_last_read() {
    run_on_scheduler(1, async {
        let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = AsyncTcpStream::connect_addr(addr).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        for _ in 0..3 {
            client.write_all(b"a").await.unwrap();
            timeout(Duration::from_secs(5), server.readable())
                .await
                .expect("the data was not reported")
                .unwrap();
            assert_eq!(server.read(&mut [0; 16]).await.unwrap(), 1);
        }
    });
}

#[test]
fn keepalive_is_set_on_the_socket() {
    let (on, off) = run_on_scheduler(1, async {
        let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stream = AsyncTcpStream::connect(&addr.to_string()).await.unwrap();
        let off = stream.keepalive().unwrap();
        stream
            .set_keepalive(Duration::from_secs(15), Duration::from_secs(15), 3)
            .unwrap();
        (stream.keepalive().unwrap(), off)
    });
    assert_eq!((on, off), (true, false));
}
