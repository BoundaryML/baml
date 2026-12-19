#![cfg(unix)]

use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[tokio::test]
#[expect(
    unsafe_code,
    reason = "test queries the session and terminates a known child PID"
)]
async fn subprocess_detached_creates_os_session() {
    let output = baml_test!(
        r#"
        function main() -> int {
            let child = baml.sys.subprocess("sleep", args = ["2"], detached = true,
                stdin = "ignore", stdout = "ignore", stderr = "ignore");
            child.pid()
        }
    "#
    );
    let Ok(BexExternalValue::Int(pid)) = output.result else {
        panic!("{:?}", output.result);
    };
    let pid = i32::try_from(pid).unwrap();
    let session = unsafe { libc::getsid(pid) };
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
    assert_eq!(session, pid, "detached means a new OS session");
}
