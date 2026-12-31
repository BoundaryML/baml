"""Static contract for inferred and explicitly-bound generic BAML calls."""

from typing_extensions import assert_type

from baml_sdk import reflect
from baml_sdk.generic_tests import (
    GenericBox,
    apply,
    identity,
    identity_with_default,
    one_type_arg,
    optional_only,
    parse_as,
    two_in_union,
    two_in_union_with_values,
)


def int_to_str(value: int) -> str:
    return str(value)


async def inferred_async_calls() -> None:
    # Required value arguments infer own TypeVars for free async functions,
    # instance methods, and static methods. A later default stays keyword-only and
    # does not make `_types=` required when every TypeVar is already inferable.
    assert_type(await identity(42), int)
    assert_type(await identity("inferred"), str)
    assert_type(await GenericBox[int](value=42).pair_with("inferred"), str)
    assert_type(await identity_with_default(42), int)
    assert_type(await identity_with_default("inferred", label="named"), str)
    assert_type(
        await GenericBox[int](value=42).pair_with_default("inferred", label="named"),
        str,
    )
    await GenericBox.new(42)
    await GenericBox.new_with_default(42, label="named")
    assert_type(await two_in_union_with_values(1, "left", True), str)

    # Defaulted value positions remain runtime inference sources even when omitted.
    await optional_only()
    await optional_only(x=7)
    await optional_only(_types={"T": int})

    # Reflected BAML type handles are also valid type tokens. Cover both generated
    # stub shapes: inferable generics make `_types` optional, while body-only
    # generics require it.
    reflected_int: reflect.Type = reflect.Type.of(int)
    await optional_only(_types={"T": reflected_int})
    assert_type(await one_type_arg(_types={"T": reflected_int}), str)

    # Return/body-only TypeVars cannot be inferred from a value argument. The
    # explicit `_types=` surface remains accepted for those calls.
    await parse_as("42", _types={"T": int})
    assert_type(await one_type_arg(_types={"T": int}), str)
    assert_type(await GenericBox.static_type_name(_types={"V": int}), str)
    await apply(int_to_str, 42, _types={"T": int, "R": str})

    # These ignores are negative assertions: Pyright is configured to reject an
    # unnecessary ignore, so each line proves the generated stub requires `_types`.
    await one_type_arg()  # pyright: ignore[reportCallIssue]
    await parse_as("42")  # pyright: ignore[reportCallIssue]
    await GenericBox.static_type_name()  # pyright: ignore[reportCallIssue]
    await apply(int_to_str, 42)  # pyright: ignore[reportCallIssue]
    await two_in_union(42)  # pyright: ignore[reportCallIssue]
