"""A function whose return type is a projection through a pinned bound.

``pinned_projection.take_source<T extends Source<Item = string>>(source: T) ->
T.Item``: the symbol pool reads ``T.Item`` as ``str``, so the stub types the
result and the call must work through the bridge.
"""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.pinned_projection import TextSource, take_source, take_source_sync


# SDK_PARITY_LINT(skip): calls a function only Rust, Go and Python check by host call
def test_pinned_projection_take_source_round_trips():
    assert take_source_sync(TextSource(text="ok")) == "ok"


# SDK_PARITY_LINT(skip): calls a function only Rust, Go and Python check by host call
async def test_pinned_projection_take_source_async_round_trips():
    assert await take_source(TextSource(text="async")) == "async"
