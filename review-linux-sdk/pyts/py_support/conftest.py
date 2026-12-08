# Counts a test that fails with NativeUnavailableError (anywhere in its
# exception chain) as "not available", and logs every test's outcome as one
# JSON line to $FX_RESULTS.
import json, os
import pytest
from baml_sdk._baml_native import NativeUnavailableError

_OUT = os.environ.get("FX_RESULTS")

def _unavailable(e):
    seen = set()
    stack = [e]
    while stack:
        e = stack.pop()
        if e is None or id(e) in seen:
            continue
        seen.add(id(e))
        if isinstance(e, NativeUnavailableError):
            return e
        stack += [e.__cause__, e.__context__] + list(getattr(e, "exceptions", ()) or ())
    return None

def _log(rec):
    if _OUT:
        with open(_OUT, "a") as f:
            f.write(json.dumps(rec) + "\n")

@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_makereport(item, call):
    outcome = yield
    rep = outcome.get_result()
    if call.excinfo is not None and rep.failed:
        u = _unavailable(call.excinfo.value)
        if u is not None:
            rep.outcome = "skipped"
            rep.longrepr = (str(item.fspath), 0, "NATIVE_UNAVAILABLE: " + str(u))
            _log({"test": item.nodeid, "status": "unavailable", "why": str(u)})
            return
    if rep.when == "call" or (rep.when == "setup" and not rep.passed):
        if hasattr(rep, "wasxfail"):
            status = "xfail"
        else:
            status = rep.outcome
        why = ""
        if rep.failed or rep.skipped:
            why = str(rep.longrepr)[-600:]
        _log({"test": item.nodeid, "status": status, "why": why})

def pytest_collectreport(report):
    if report.failed:
        _log({"test": report.nodeid, "status": "collection_error", "why": str(report.longrepr)[-400:]})

# A per-test watchdog (the fixture venv has no pytest-timeout): a test still
# running after FX_TEST_SECS (default 60) fails with TimeoutError where the
# main thread next runs Python code, so one hang does not cost the run.
import signal

_SECS = int(os.environ.get("FX_TEST_SECS", "60"))


def _on_alarm(signum, frame):
    raise TimeoutError(f"test still running after {_SECS} s (harness watchdog)")

@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_call(item):
    old = signal.signal(signal.SIGALRM, _on_alarm)
    signal.alarm(_SECS)
    try:
        yield
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, old)
