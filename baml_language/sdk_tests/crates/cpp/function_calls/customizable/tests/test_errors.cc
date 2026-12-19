#include <baml_sdk.h>
#include <baml_test.h>

#include <string>

namespace baml_json = baml_sdk::baml::json;
using baml_sdk::raises_test::ParseError;
using baml_sdk::raises_test::TimeoutError;
using baml_sdk::throws_test::MyError;

BAML_TEST(errors_stdlib_error_surfaces_typed) {
  try {
    baml_sdk::throws_test::ParseJson("{not valid json");
    baml_test::fail("ParseJson did not throw");
  } catch (const baml::thrown<baml::variant<baml_json::ParseError>>& e) {
    BAML_ASSERT(std::holds_alternative<baml_json::ParseError>(e.value));
  }
}

BAML_TEST(errors_user_throw_surfaces_declared_instance) {
  try {
    baml_sdk::throws_test::ThrowMyError();
    baml_test::fail("ThrowMyError did not throw");
  } catch (const baml::thrown<baml::variant<MyError>>& e) {
    const MyError got = baml::match(e.value,
                                    [](const MyError& m) { return m; });
    BAML_ASSERT((got == MyError{42, "boom"}));
    BAML_ASSERT(e.is<MyError>());
    BAML_ASSERT(!e.is<ParseError>());
  }
}

BAML_TEST(errors_union_throws_preserves_class_name) {
  std::string single_name;
  try {
    baml_sdk::raises_test::Reparse("x");
    baml_test::fail("Reparse did not throw");
  } catch (const baml::thrown<baml::variant<ParseError>>& e) {
    single_name = e.class_name();
  }
  try {
    baml_sdk::raises_test::LoadDoc("x");
    baml_test::fail("LoadDoc did not throw");
  } catch (const baml::thrown<baml::variant<TimeoutError, ParseError>>& e) {
    BAML_ASSERT_EQ(single_name, std::string("user.raises_test.ParseError"));
    BAML_ASSERT_EQ(e.class_name(), single_name);
    const bool is_parse = baml::match(
        e.value,
        [](const ParseError&) { return true; },
        [](const TimeoutError&) { return false; });
    BAML_ASSERT(is_parse);
  }
}

BAML_TEST(errors_async_sibling_throws_typed) {
  try {
    baml_sdk::throws_test::ThrowMyError_async().get();
    baml_test::fail("ThrowMyError_async did not throw");
  } catch (const baml::thrown<baml::variant<MyError>>& e) {
    BAML_ASSERT((e.get<MyError>() == MyError{42, "boom"}));
  }
}

BAML_TEST(errors_typed_throw_is_still_a_baml_error) {
  try {
    baml_sdk::throws_test::ThrowMyError();
    baml_test::fail("ThrowMyError did not throw");
  } catch (const baml::error& e) {
    BAML_ASSERT_EQ(e.class_name(), std::string("user.throws_test.MyError"));
    BAML_ASSERT(e.is<MyError>());
    BAML_ASSERT((e.get<MyError>() == MyError{42, "boom"}));
  }
}
