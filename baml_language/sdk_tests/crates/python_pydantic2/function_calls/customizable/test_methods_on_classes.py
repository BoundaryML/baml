
import baml_sdk  # noqa: F401  — initializes the BAML runtime
from baml_sdk.methods_on_classes import Greeter


def test_methods_on_classes_method_bindings_exist():
    assert callable(Greeter.create_sync)
    assert callable(Greeter.create)
    assert callable(Greeter.who_sync)
    assert callable(Greeter.who)
    assert callable(Greeter.greet_sync)
    assert callable(Greeter.greet)


def test_methods_on_classes_static_create_round_trips():
    g = Greeter.create_sync("ada")
    assert isinstance(g, Greeter)
    assert g.name == "ada"


async def test_methods_on_classes_static_create_async_round_trips():
    g = await Greeter.create("grace")
    assert isinstance(g, Greeter)
    assert g.name == "grace"


def test_methods_on_classes_instance_who_round_trips():
    g = Greeter.create_sync("hopper")
    assert g.who_sync() == "hopper"


async def test_methods_on_classes_instance_who_async_round_trips():
    g = await Greeter.create("hopper")
    assert await g.who() == "hopper"


def test_methods_on_classes_instance_greet_with_arg_round_trips():
    g = Greeter.create_sync("lovelace")
    assert g.greet_sync("hi") == "hi"


async def test_methods_on_classes_instance_greet_async_with_arg_round_trips():
    g = await Greeter.create("lovelace")
    assert await g.greet("hi") == "hi"
