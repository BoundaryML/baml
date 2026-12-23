// The `Timeout` thrown when `with_timeout`'s deadline passes names the
// deadline that fired.

function wtt_expired() -> string {
    baml.future.with_timeout(baml.time.Duration.from_milliseconds(15), () -> {
        baml.sys.sleep(baml.time.Duration.from_seconds(60));
        "never"
    }) catch (e) {
        let t: baml.errors.Timeout => `timeout:${t.timeout_type}`,
    }
}

function wtt_in_time() -> string {
    baml.future.with_timeout(baml.time.Duration.from_seconds(30), () -> {
        "in_time"
    }) catch (e) {
        let t: baml.errors.Timeout => "timed_out",
    }
}

test "expired_deadline_reports_the_limit_timeout_type" {
    assert.equal(wtt_expired(), "timeout:limit")
}

test "body_finishing_in_time_is_not_a_timeout" {
    assert.equal(wtt_in_time(), "in_time")
}
