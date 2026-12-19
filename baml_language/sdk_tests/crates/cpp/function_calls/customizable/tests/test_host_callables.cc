#include <baml_sdk.h>
#include <baml_test.h>

#include <cstddef>
#include <exception>
#include <functional>
#include <string>
#include <utility>
#include <vector>

using baml_sdk::host_callable_tests::Person;
using baml_sdk::host_callable_tests::ValidationError;
using baml_sdk::throws_test::MyError;

BAML_TEST(host_callables_simple_sync_callable_returns_string) {
  const std::string result = baml_sdk::host_callable_tests::call_with_callback(
      [](int64_t x) { return "got " + std::to_string(x); }, 5);
  BAML_ASSERT_EQ(result, std::string("got 5"));
}

BAML_TEST(host_callables_two_arg_callable_unpacks_positional_args) {
  const std::string result = baml_sdk::host_callable_tests::call_with_two_args(
      [](int64_t x, std::string prefix) {
        return prefix + ":" + std::to_string(x);
      },
      7, "answer");
  BAML_ASSERT_EQ(result, std::string("answer:7"));
}

BAML_TEST(host_callables_int_return_callable_round_trip) {
  const int64_t result = baml_sdk::host_callable_tests::call_int_callback(
      [](int64_t x) { return x * 2; }, 21);
  BAML_ASSERT_EQ(result, int64_t{42});
}

BAML_TEST(baml_closure_is_a_native_callable_with_host_language_arguments) {
  const auto add_ten = baml_sdk::host_callable_tests::make_adder(10);
  BAML_ASSERT_EQ(add_ten(5), int64_t{15});
  BAML_ASSERT_EQ(add_ten(7), int64_t{17});
}

BAML_TEST(baml_closure_decodes_multiple_args_and_structured_return_values) {
  const auto build = baml_sdk::host_callable_tests::make_pair_builder(30);
  const Person ada = build(12, "Ada");
  BAML_ASSERT_EQ(ada.name, std::string("Ada"));
  BAML_ASSERT_EQ(ada.age, int64_t{42});
  const Person grace = build(5, "Grace");
  BAML_ASSERT_EQ(grace.name, std::string("Grace"));
  BAML_ASSERT_EQ(grace.age, int64_t{35});
}

BAML_TEST(baml_closure_is_reusable_and_retains_mutable_captures) {
  const auto next_value = baml_sdk::host_callable_tests::make_counter(40);
  BAML_ASSERT_EQ(next_value(), int64_t{41});
  BAML_ASSERT_EQ(next_value(), int64_t{42});
}

BAML_TEST(host_callable_hof_receives_a_baml_closure) {
  int calls = 0;
  const int64_t result = baml_sdk::host_callable_tests::hof(
      [&calls](const baml::function<int64_t(int64_t)>& f) {
        ++calls;
        const std::function<int64_t(int64_t)> plus_one = f;
        return plus_one(41) * 100 + f(1) * 2;
      });
  BAML_ASSERT_EQ(result, int64_t{4204});
  BAML_ASSERT_EQ(calls, 1);
}

BAML_TEST(host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run) {
  const int64_t result = baml_sdk::host_callable_tests::two_cbs(
      [](int64_t x) { return x * 10; }, [](int64_t x) { return x * 100; });
  BAML_ASSERT_EQ(result, int64_t{210});
}

BAML_TEST(host_callable_void_signatures) {
  std::vector<std::string> seen;

  BAML_ASSERT_EQ(
      baml_sdk::host_callable_tests::call_void_callback(
          [&seen](int64_t value) { seen.push_back(std::to_string(value)); }, 1),
      int64_t{1});
  const auto two = [&seen](int64_t value, std::string label) {
    seen.push_back(std::to_string(value) + ":" + label);
  };
  BAML_ASSERT_EQ(
      baml_sdk::host_callable_tests::call_void_callback_two_args(two, 2, "two"),
      int64_t{2});
  BAML_ASSERT_EQ(baml_sdk::host_callable_tests::call_void_callback_three_args(
                     [&seen](int64_t value, std::string label, bool flag) {
                       seen.push_back(std::to_string(value) + ":" + label +
                                      ":" + (flag ? "true" : "false"));
                     },
                     3, "three", true),
                 int64_t{3});

  baml_sdk::host_callable_tests::call_throwing_void_callback(
      [&seen](int64_t value) { seen.push_back(std::to_string(value)); }, 4);
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_throwing_void_callback(
        [](int64_t) { throw std::runtime_error("void failed"); }, 4);
    baml_test::fail("call_throwing_void_callback did not throw");
  } catch (const std::runtime_error& e) {
    threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("void failed"));
  }
  BAML_ASSERT(threw);

  const auto nothing = baml_sdk::host_callable_tests::make_void_callback();
  nothing();

  const auto forward = baml_sdk::host_callable_tests::make_void_forwarder(two);
  forward(5, "five");
  forward(6, "six");

  BAML_ASSERT((seen == std::vector<std::string>{"1", "2:two", "3:three:true",
                                                "4", "5:five", "6:six"}));
}

BAML_TEST(
    host_callables_throwing_callable_round_trips_original_host_exception) {
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string { throw std::runtime_error("nope"); }, 1);
    baml_test::fail("call_with_callback did not throw");
  } catch (const std::runtime_error& e) {
    threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("nope"));
  }
  BAML_ASSERT(threw);
}

BAML_TEST(
    host_callables_throwing_callable_out_of_range_round_trips_with_identity) {
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string { throw std::out_of_range("missing"); }, 1);
    baml_test::fail("call_with_callback did not throw");
  } catch (const std::out_of_range& e) {
    threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("missing"));
  }
  BAML_ASSERT(threw);
}

namespace {
class MyDomainError : public std::exception {
 public:
  MyDomainError(std::string message, int code)
      : message_(std::move(message)), code(code) {}
  const char* what() const noexcept override { return message_.c_str(); }

  int code;

 private:
  std::string message_;
};
}

BAML_TEST(
    host_callables_throwing_callable_custom_host_exception_round_trips_with_identity) {
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string {
          throw MyDomainError("custom domain failure", 42);
        },
        1);
    baml_test::fail("call_with_callback did not throw");
  } catch (const MyDomainError& e) {
    threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("custom domain failure"));
    BAML_ASSERT_EQ(e.code, 42);
  }
  BAML_ASSERT(threw);
}

BAML_TEST(
    host_callables_throwing_callable_hostthrow_codegenned_class_is_caught_in_baml) {
  const std::string result =
      baml_sdk::host_callable_tests::call_with_typed_throws(
          [](int64_t) -> std::string {
            throw baml::host_throw<ValidationError>(ValidationError{
                4, "bad shape", {"name", "age", "email", "phone"}});
          },
          1);
  BAML_ASSERT_EQ(result, std::string("caught: bad shape"));
}

BAML_TEST(
    host_callables_throwing_callable_hostthrow_propagates_back_with_typed_fields) {
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_typed_throws_propagating(
        [](int64_t) -> std::string {
          throw baml::host_throw<ValidationError>(
              ValidationError{7, "propagated through", {"x", "y"}});
        },
        1);
    baml_test::fail("call_with_typed_throws_propagating did not throw");
  } catch (const baml::error& e) {
    threw = true;
    BAML_ASSERT(e.is<ValidationError>());
    const ValidationError decoded = e.get<ValidationError>();
    BAML_ASSERT_EQ(decoded.code, int64_t{7});
    BAML_ASSERT_EQ(decoded.message, std::string("propagated through"));
    BAML_ASSERT((decoded.fields == std::vector<std::string>{"x", "y"}));
  }
  BAML_ASSERT(threw);
}

BAML_TEST(host_callables_multiple_throws_in_flight_do_not_collide_in_registry) {
  bool first_threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string { throw std::runtime_error("first"); }, 1);
  } catch (const std::runtime_error& e) {
    first_threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("first"));
  }
  bool second_threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string { throw std::runtime_error("second"); }, 2);
  } catch (const std::runtime_error& e) {
    second_threw = true;
    BAML_ASSERT_EQ(std::string(e.what()), std::string("second"));
  }
  BAML_ASSERT(first_threw && second_threw);
}

BAML_TEST(host_callables_lambda_round_trip) {
  const std::string tag = "lambda";
  const std::string result = baml_sdk::host_callable_tests::call_with_callback(
      [tag](int64_t x) { return tag + "-" + std::to_string(x); }, 99);
  BAML_ASSERT_EQ(result, std::string("lambda-99"));
}

BAML_TEST(host_callables_multiple_callable_keys_are_distinct) {
  int count_a = 0;
  int count_b = 0;
  const std::string a = baml_sdk::host_callable_tests::call_with_callback(
      [&count_a](int64_t x) {
        ++count_a;
        return "a:" + std::to_string(x);
      },
      1);
  const std::string b = baml_sdk::host_callable_tests::call_with_callback(
      [&count_b](int64_t x) {
        ++count_b;
        return "b:" + std::to_string(x);
      },
      2);
  BAML_ASSERT_EQ(a, std::string("a:1"));
  BAML_ASSERT_EQ(b, std::string("b:2"));
  BAML_ASSERT(count_a == 1 && count_b == 1);
}

BAML_TEST(host_callables_class_callback_round_trips_class_value) {
  const std::string result =
      baml_sdk::host_callable_tests::call_with_class_callback(
          [](Person p) { return p.name + " is " + std::to_string(p.age); },
          Person{"Ada", 37});
  BAML_ASSERT_EQ(result, std::string("Ada is 37"));
}

BAML_TEST(host_callables_call_repeatedly_invokes_callback_n_times) {
  std::vector<int64_t> invocations;
  const std::vector<std::string> results =
      baml_sdk::host_callable_tests::call_repeatedly(
          [&invocations](int64_t x) {
            invocations.push_back(x);
            return "item-" + std::to_string(x);
          },
          5);
  BAML_ASSERT((results == std::vector<std::string>{"item-0", "item-1", "item-2",
                                                   "item-3", "item-4"}));
  BAML_ASSERT((invocations == std::vector<int64_t>{0, 1, 2, 3, 4}));
}

BAML_TEST(host_callables_call_repeatedly_with_zero_n_returns_empty_list) {
  std::vector<int64_t> invocations;
  const std::vector<std::string> results =
      baml_sdk::host_callable_tests::call_repeatedly(
          [&invocations](int64_t x) {
            invocations.push_back(x);
            return std::string();
          },
          0);
  BAML_ASSERT(results.empty());
  BAML_ASSERT(invocations.empty());
}

BAML_TEST(
    host_callables_call_with_throwing_in_baml_catches_host_callable_error) {
  const std::string result = baml_sdk::host_callable_tests::call_with_throwing(
      [](int64_t) -> std::string {
        throw std::runtime_error("boom from host");
      },
      1);
  BAML_ASSERT_EQ(result, std::string("caught:std::runtime_error"));
}

static int64_t optional_args_cb(int64_t x, baml::arg<int64_t> y,
                                baml::arg<int64_t> z) {
  const int64_t y_val = y.is_set() ? y.value() : 8;
  const int64_t z_val = z.is_set() ? z.value() : 9;
  return x * 100 + y_val * 10 + z_val;
}

BAML_TEST(host_callables_optional_args_all_unset_apply_host_defaults) {
  const std::vector<int64_t> results =
      baml_sdk::host_callable_tests::call_callback_with_optional_args_all_unset(
          optional_args_cb, 5);
  BAML_ASSERT((results == std::vector<int64_t>{589}));
}

BAML_TEST(host_callables_optional_args_partially_set_deliver_by_name) {
  const std::vector<int64_t> results = baml_sdk::host_callable_tests::
      call_callback_with_optional_args_partially_set(optional_args_cb, 5);
  BAML_ASSERT((results == std::vector<int64_t>{529, 583}));
}

BAML_TEST(host_callables_optional_args_all_set_deliver_both) {
  const std::vector<int64_t> results =
      baml_sdk::host_callable_tests::call_callback_with_optional_args_all_set(
          optional_args_cb, 5);
  BAML_ASSERT((results == std::vector<int64_t>{523}));
}

namespace {

baml_sdk::baml::json::json nested_list(std::size_t levels) {
  baml_sdk::baml::json::json value{int64_t{1}};
  for (std::size_t i = 0; i < levels; ++i) {
    std::vector<::baml::box<baml_sdk::baml::json::json>> list;
    list.emplace_back(std::move(value));
    value = baml_sdk::baml::json::json{std::move(list)};
  }
  return value;
}

template <typename Call>
void expect_panic(const Call& call, const std::string& class_name,
                  const std::string& detail) {
  try {
    call();
  } catch (const baml::panic& e) {
    if (e.class_name() != class_name ||
        e.message().find(detail) == std::string::npos)
      baml_test::fail("expected " + class_name + " (" + detail + "), got " +
                      e.class_name() + ": " + e.what());
    return;
  } catch (const std::exception& e) {
    baml_test::fail("expected " + class_name +
                    ", got an exception: " + e.what());
  }
  baml_test::fail("expected " + class_name + ", the call returned");
}

}

BAML_TEST(host_callables_unfit_callback_result_is_a_contract_violation) {
  expect_panic(
      [] {
        baml_sdk::host_callable_tests::call_float_bigint_union_callback([] {
          return ::baml::variant<::baml::bigint, double>(
              ::baml::bigint("twelve"));
        });
      },
      "baml.panics.HostContractViolation", "malformed decimal bigint");
}

BAML_TEST(host_callables_typed_throw_too_deep_is_a_bridge_failure) {
  expect_panic(
      [] {
        baml_sdk::host_callable_tests::call_with_callback(
            [](int64_t) -> std::string {
              throw baml::host_throw<baml_sdk::baml::json::json>(
                  nested_list(60));
            },
            1);
      },
      "baml.panics.SdkPanic", "deeper than the 100 nested messages the wire");
}

BAML_TEST(host_callables_forwarded_baml_error_is_thrown_as_itself) {
  bool threw = false;
  try {
    baml_sdk::host_callable_tests::call_with_callback(
        [](int64_t) -> std::string {
          baml_sdk::throws_test::ThrowMyError();
          return "unreachable";
        },
        1);
  } catch (const baml::panic& e) {
    baml_test::fail(std::string("a forwarded error became a panic: ") +
                    e.what());
  } catch (const baml::error& e) {
    threw = true;
    BAML_ASSERT_EQ(e.class_name(), std::string("user.throws_test.MyError"));
    BAML_ASSERT(e.is<MyError>());
    BAML_ASSERT((e.get<MyError>() == MyError{42, "boom"}));
    BAML_ASSERT((e.get<MyError>() == MyError{42, "boom"}));
  }
  BAML_ASSERT(threw);
}

BAML_TEST(host_callables_forwarded_cancellation_stays_a_panic_under_throws) {
  bool cancelled = false;
  try {
    baml_sdk::host_callable_tests::call_with_typed_throws_propagating(
        [](int64_t) -> std::string {
          auto sleeping = baml_sdk::throws_test::SleepMs_async(60000);
          sleeping.cancel();
          sleeping.get();
          return "unreachable";
        },
        1);
  } catch (const baml::cancelled& e) {
    cancelled = true;
    BAML_ASSERT_EQ(e.class_name(), std::string("baml.panics.Cancelled"));
  } catch (const std::exception& e) {
    baml_test::fail(std::string("expected the forwarded cancellation, got ") +
                    e.what());
  }
  BAML_ASSERT(cancelled);
}
