use std::{
    io::{Read as _, Write as _},
    path::PathBuf,
    time::{Duration, Instant},
};

use baml_sdk::replay::replay_serve_until_shutdown_sync;

static REPLAY_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn recording_path(name: &str) -> PathBuf {
    for parent in std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors() {
        if parent.file_name().is_some_and(|dir| dir == "sdk_tests") {
            let rec = parent
                .join("fixtures")
                .join("llm_functions")
                .join("recordings")
                .join(format!("{name}.snap.sse"));
            assert!(rec.exists(), "missing recording {}", rec.display());
            return rec;
        }
    }
    panic!("could not locate the sdk_tests/ ancestor directory");
}

struct RunningServer {
    addr: String,
    thread: Option<std::thread::JoinHandle<Result<String, String>>>,
    addr_file: PathBuf,
}

fn _running_server(recording: &str) -> RunningServer {
    let rec = recording_path(recording);
    let addr_file = std::env::temp_dir().join(format!(
        "baml_replay_{}_{:?}_{}",
        std::process::id(),
        std::thread::current().id(),
        recording
    ));
    let _ = std::fs::remove_file(&addr_file);

    let rec_arg = rec.to_string_lossy().into_owned();
    let addr_file_arg = addr_file.to_string_lossy().into_owned();
    let mut thread = Some(std::thread::spawn(move || {
        replay_serve_until_shutdown_sync(rec_arg, addr_file_arg).map_err(|e| format!("{e:?}"))
    }));

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut addr = None;
    while Instant::now() < deadline {
        if thread.as_ref().is_some_and(|t| t.is_finished()) {
            match thread.take().expect("just checked is_finished").join() {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => panic!("replay server thread failed: {e}"),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        if let Ok(text) = std::fs::read_to_string(&addr_file)
            && !text.trim().is_empty()
        {
            addr = Some(text.trim().to_string());
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(addr) = addr else {
        panic!("replay server did not bind within 10s");
    };

    unsafe {
        std::env::set_var("BAML_REPLAY_BASE_URL", format!("http://{addr}"));
        std::env::set_var("BAML_REPLAY_API_KEY", "replay-test-key");
    }
    RunningServer {
        addr,
        thread,
        addr_file,
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = post_shutdown(&self.addr);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.addr_file);
        unsafe {
            std::env::remove_var("BAML_REPLAY_BASE_URL");
            std::env::remove_var("BAML_REPLAY_API_KEY");
        }
    }
}

fn post_shutdown(addr: &str) -> std::io::Result<()> {
    let mut stream = std::net::TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    write!(
        stream,
        "POST /__replay__/shutdown HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\
         \r\n"
    )?;
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    Ok(())
}

pub fn replay_server<T>(recording_path: &str, test: impl FnOnce() -> T) -> T {
    let _env_guard = REPLAY_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _server = _running_server(recording_path);
    test()
}

pub async fn replay_server_async<T>(recording_path: &str, test: impl Future<Output = T>) -> T {
    let _env_guard = REPLAY_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _server = _running_server(recording_path);
    test.await
}
