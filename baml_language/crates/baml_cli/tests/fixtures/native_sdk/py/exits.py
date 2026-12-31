# Makes async calls (some that wait), then returns: the process must exit by itself.
import asyncio, baml_sdk as s
print(asyncio.run(s.echo_int(1)), asyncio.run(s.echo_int(2)), asyncio.run(s.nap(10)))
async def main():
    t = asyncio.create_task(s.nap(5000)); await asyncio.sleep(0.01); t.cancel()
    try: await t
    except asyncio.CancelledError: print("cancelled")
    try: await s.nap(5000, _baml={"timeout_ms": 20})
    except BaseException as e: print(type(e).__name__)
asyncio.run(main())
print(asyncio.run(s.nap(5)))
print("returned")
