
def test_generic_generic():
    from baml_sdk.generics import make_wrapper_methods_sync

    w = make_wrapper_methods_sync("hello")
    assert w.get_value_or_marker_sync() == "hello"


def test_generic_generic_wrapper_get_value():
    from baml_sdk.generics import make_wrapper_methods_sync

    w = make_wrapper_methods_sync("hello")
    assert w.get_value_sync() == "hello"
