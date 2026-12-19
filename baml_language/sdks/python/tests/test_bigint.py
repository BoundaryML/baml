
import pytest

from baml_bridge import BamlRuntime, call_function_sync, call_function


BIGINT_BAML = """\
function EchoBigint(x: bigint) -> bigint {
    x
}
"""


def make_runtime(baml_source: str) -> BamlRuntime:
    return BamlRuntime.initialize_runtime(".", {"main.baml": baml_source})


class TestBigintRoundTripSync:
    @pytest.mark.parametrize("small", [42, -42, 0])
    def test_small_int_is_no_bigint_without_a_declared_type(self, small):
        rt = make_runtime(BIGINT_BAML)
        with pytest.raises(TypeError, match="does not match the declared type `bigint`"):
            call_function_sync(rt, "EchoBigint", {"x": small})

    def test_large_positive(self):
        rt = make_runtime(BIGINT_BAML)
        huge = 99999999999999999999
        result = call_function_sync(rt, "EchoBigint", {"x": huge})
        assert result.result() == huge

    def test_large_negative(self):
        rt = make_runtime(BIGINT_BAML)
        huge_neg = -99999999999999999999
        result = call_function_sync(rt, "EchoBigint", {"x": huge_neg})
        assert result.result() == huge_neg


class TestBigintRoundTripAsync:
    async def test_large_positive(self):
        rt = make_runtime(BIGINT_BAML)
        huge = 99999999999999999999
        result = await call_function(rt, "EchoBigint", {"x": huge})
        assert result.result() == huge

    async def test_large_negative(self):
        rt = make_runtime(BIGINT_BAML)
        huge_neg = -(2**128)
        result = await call_function(rt, "EchoBigint", {"x": huge_neg})
        assert result.result() == huge_neg


PLUS_ONE_BAML = """\
function PlusOne(x: bigint) -> bigint {
    x + 1n
}
"""


class TestBigintParameterIsExact:
    @pytest.mark.parametrize("small", [42, -5])
    def test_bigint_param_refuses_a_small_python_int(self, small):
        rt = make_runtime(PLUS_ONE_BAML)
        with pytest.raises(TypeError, match="does not match the declared type `bigint`"):
            call_function_sync(rt, "PlusOne", {"x": small})

    def test_bigint_param_takes_a_python_int_beyond_the_engine_integer(self):
        rt = make_runtime(PLUS_ONE_BAML)
        huge = 2**70
        result = call_function_sync(rt, "PlusOne", {"x": huge})
        assert result.result() == huge + 1
