"""Instances the runtime keeps to itself (`baml.hash.DefaultHasher`) cross as
references: one passed back is the same instance, wherever a class can sit.
Its state shows which instance a call reached: one hasher fed "a" and then
"b" hashes as a fresh one fed "ab"."""

import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.baml.hash import DefaultHasher
from baml_sdk.references import (
    HasherMarker,
    describe_hasher_or_marker,
    hash_after,
    hasher_or_marker,
    hasher_through_callback,
    hasher_twice,
    hasher_under,
    hold_hasher,
    make_hasher,
    maybe_hasher,
    same_hasher,
)


async def test_references_a_returned_instance_passed_back_is_the_same_instance():
    hasher = await make_hasher()
    await hash_after(hasher, "a")
    fed_twice = await hash_after(hasher, "b")
    assert fed_twice == await hash_after(await make_hasher(), "ab")
    # Negative control: a fresh hasher fed only "b" differs.
    assert fed_twice != await hash_after(await make_hasher(), "b")


async def test_references_one_engine_instance_is_one_reference():
    hasher = await make_hasher()
    assert isinstance(hasher, DefaultHasher)
    assert await same_hasher(hasher) == hasher
    assert await make_hasher() != hasher


async def test_references_containers_hold_the_instance():
    hasher = await make_hasher()
    assert isinstance(await maybe_hasher(True), DefaultHasher)
    assert await maybe_hasher(False) is None
    assert list(await hasher_twice(hasher)) == [hasher, hasher]
    assert dict((await hasher_under("key", hasher)).items()) == {"key": hasher}


async def test_references_a_field_holds_the_instance():
    hasher = await make_hasher()
    holder = await hold_hasher("label", hasher)
    assert holder.label == "label"
    assert holder.hasher == hasher


async def test_references_a_union_selects_the_instance_arm():
    assert isinstance(await hasher_or_marker(True), DefaultHasher)
    marker = await hasher_or_marker(False)
    assert isinstance(marker, HasherMarker)
    assert marker.tag == "marker"
    assert await describe_hasher_or_marker(await make_hasher()) == "hasher"
    assert await describe_hasher_or_marker(HasherMarker(tag="marker")) == "marker"


async def test_references_a_callback_receives_and_returns_the_instance():
    hasher = await make_hasher()
    received = []

    def callback(value):
        received.append(value)
        return value

    assert await hasher_through_callback(hasher, callback) == hasher
    assert received == [hasher]
