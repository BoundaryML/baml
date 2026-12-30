"""Public invocation signatures, checked against the actual generated SDK."""

from typing_extensions import assert_type

from baml_sdk import BamlOptions, OptBox, hello_world, optional_args_probe, trace
from baml_sdk import host_callable_tests as baml
from baml_sdk.baml.spawn import CancelToken


def ordinary_callback(x: int, y: int = 8, z: int = 9) -> int:
    return x + y + z


async def async_surfaces() -> None:
    token = await CancelToken.new()
    options: BamlOptions = {"trace": await trace.span(), "cancel": token, "timeout_ms": 1000}
    await hello_world(_baml=options)
    await hello_world(_baml=None)
    await optional_args_probe(1, opt1=None, _baml={})
    box = await OptBox.make(1, _baml=options)
    await box.probe(2, _baml=options)
    add = await baml.make_adder(3, _baml=options)
    assert_type(add.call_sync(4, _baml=options), int)
    await hello_world(_baml={"unknown": True})  # type: ignore[typeddict-unknown-key]
    await hello_world(_baml={"cancel": object()})  # type: ignore[typeddict-item]
    await hello_world(_ctx=None)  # type: ignore[call-arg]
    await add(4, _types={"T": int})  # type: ignore[call-arg]
    await baml.call_callback_with_optional_args_all_unset(ordinary_callback, 5, _baml=options)
    assert_type(await add(4, _baml=options), int)
    active = trace.current_cancel_token()
    if active is not None:
        assert_type(active, CancelToken)
        await active.cancel()
