
import asyncio
import sys

from baml_bridge import BamlError, shutdown_runtime
from baml_sdk import trace
from baml_sdk.lorem import (
    trace_stream_doc_stream,
    trace_stream_string_stream,
)
from replay_harness import replay_server


@replay_server(recording_path="replay_extract_string")
async def record(marker):
    def options(case):
        return {
            "trace": trace.context_sync(
                metadata={"stream_audit": marker, "case": case}, distinct_id="u1"
            )
        }

    @trace.instrument
    async def create():
        return await trace_stream_string_stream("Ada", _baml=options("escaped"))

    stream = await create()
    async for _ in stream:
        pass
    await stream.final()

    root = await trace_stream_string_stream("Ada", _baml=options("root"))
    await root.final()

    @trace.instrument
    async def together():
        first = await trace_stream_string_stream(
            "Ada", _baml=options("concurrent-string")
        )
        second = await trace_stream_doc_stream(
            "Ada", _baml=options("concurrent-doc")
        )
        await asyncio.gather(
            first.final(), second.final(), return_exceptions=True
        )

    await together()

    abandoned = await trace_stream_string_stream(
        "Ada", _baml=options("abandoned")
    )
    del abandoned

    failure = await trace_stream_doc_stream("Ada", _baml=options("parse-error"))
    try:
        async for _ in failure:
            pass
        await failure.final()
    except BamlError:
        pass


if __name__ == "__main__":
    asyncio.run(record(sys.argv[1]))
    shutdown_runtime()
