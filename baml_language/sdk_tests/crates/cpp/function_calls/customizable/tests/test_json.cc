#include <baml_sdk.h>
#include <baml_test.h>

#include <cstddef>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

using baml_sdk::baml::json::json;
using baml_sdk::baml::json::PathError;

namespace {

using JsonMap = std::unordered_map<std::string, ::baml::box<json>>;
using JsonList = std::vector<::baml::box<json>>;

json jstr(const char* s) { return json{std::string(s)}; }

json nested_json_list(std::size_t levels) {
  json value{int64_t{1}};
  for (std::size_t i = 0; i < levels; ++i) {
    JsonList list;
    list.emplace_back(std::move(value));
    value = json{std::move(list)};
  }
  return value;
}

json nested_json_object(std::size_t levels) {
  json value{int64_t{1}};
  for (std::size_t i = 0; i < levels; ++i) {
    JsonMap map;
    map.emplace("k", std::move(value));
    value = json{std::move(map)};
  }
  return value;
}

template <typename Call>
void expect_argument_refusal(const Call& call) {
  try {
    call();
  } catch (const baml::panic& e) {
    baml_test::fail(
        std::string("expected the argument refusal, got a panic: ") + e.what());
  } catch (const baml::error& e) {
    if (e.message().find("deeper than the 100 nested messages the wire") ==
        std::string::npos) {
      baml_test::fail(std::string("expected the argument refusal, got: ") +
                      e.what());
    }
    return;
  }
  baml_test::fail("a value nested past the wire limit crossed");
}

template <typename Call>
void expect_bridge_failure(const Call& call) {
  try {
    call();
  } catch (const baml::panic& e) {
    if (e.class_name() != "baml.panics.SdkPanic" ||
        e.message().find("deeper than the 100 nested messages the wire") ==
            std::string::npos) {
      baml_test::fail(std::string("expected SdkPanic, got ") + e.class_name() +
                      ": " + e.what());
    }
    return;
  } catch (const baml::error& e) {
    baml_test::fail(std::string("expected SdkPanic, got an error: ") +
                    e.class_name() + ": " + e.what());
  }
  baml_test::fail("a callback result nested past the wire limit crossed");
}

json narrowing_fixture() {
  json deep = json{JsonMap{{"deep", ::baml::box<json>(jstr("found"))}}};
  json list = json{JsonList{::baml::box<json>(json{int64_t{1}}),
                            ::baml::box<json>(std::move(deep))}};
  json nested = json{JsonMap{{"list", ::baml::box<json>(std::move(list))}}};
  return json{JsonMap{{"type", ::baml::box<json>(jstr("ok"))},
                      {"nested", ::baml::box<json>(std::move(nested))}}};
}

}

BAML_TEST(host_supplied_json_supports_typed_narrowing) {
  const json object = narrowing_fixture();

  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(object),
                 std::string("object"));
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(
                     json{JsonList{::baml::box<json>(json{int64_t{1}})}}),
                 std::string("array"));
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(jstr("text")),
                 std::string("string"));
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(json{int64_t{3}}),
                 std::string("other"));

  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_path_string(object, ".type"),
                 std::string("ok"));
  BAML_ASSERT_EQ(
      baml_sdk::go_json_tests::json_path_string(object, ".nested.list[1].deep"),
      std::string("found"));
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_path_string_or(
                     object, ".missing", "fallback"),
                 std::string("fallback"));

  bool threw = false;
  try {
    baml_sdk::go_json_tests::json_path_string(object, ".absent");
    baml_test::fail("json_path_string(.absent) did not throw");
  } catch (const baml::thrown<baml::variant<PathError>>& e) {
    threw = true;
    const PathError decoded = e.get<PathError>();
    BAML_ASSERT(decoded.message.find("missing field") != std::string::npos);
    BAML_ASSERT_EQ(decoded.selector, std::string(".absent"));
  }
  BAML_ASSERT(threw);
}

BAML_TEST(json_returned_from_host_callback_supports_typed_narrowing) {
  const std::string got = baml_sdk::go_json_tests::json_callback_kind(
      [](json value) {
        return json{JsonMap{{"wrapped", ::baml::box<json>(std::move(value))}}};
      },
      jstr("payload"));
  BAML_ASSERT_EQ(got, std::string("object"));
}

BAML_TEST(json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument) {
  BAML_ASSERT(baml_sdk::go_json_tests::round_trip_json(nested_json_list(30)) ==
              nested_json_list(30));
  for (const std::size_t levels : {std::size_t{60}, std::size_t{1000}}) {
    expect_argument_refusal([levels] {
      baml_sdk::go_json_tests::round_trip_json(nested_json_list(levels));
    });
    expect_argument_refusal([levels] {
      baml_sdk::go_json_tests::round_trip_json(nested_json_object(levels));
    });
  }
}

BAML_TEST(
    json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result) {
  BAML_ASSERT(baml_sdk::go_json_tests::call_json_callback(
                  [](json) { return nested_json_list(30); },
                  json{int64_t{1}}) == nested_json_list(30));
  for (const std::size_t levels : {std::size_t{60}, std::size_t{200}}) {
    expect_bridge_failure([levels] {
      baml_sdk::go_json_tests::call_json_callback(
          [levels](json) { return nested_json_list(levels); },
          json{int64_t{1}});
    });
    expect_bridge_failure([levels] {
      baml_sdk::go_json_tests::call_json_callback(
          [levels](json) { return nested_json_object(levels); },
          json{int64_t{1}});
    });
  }
}

BAML_TEST(json_nested_to_the_wire_limit_crosses_and_one_level_more_does_not) {
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(nested_json_list(48)),
                 std::string("array"));
  BAML_ASSERT_EQ(baml_sdk::go_json_tests::json_kind(nested_json_object(32)),
                 std::string("object"));
  expect_argument_refusal(
      [] { baml_sdk::go_json_tests::json_kind(nested_json_list(49)); });
  expect_argument_refusal(
      [] { baml_sdk::go_json_tests::json_kind(nested_json_object(33)); });

  BAML_ASSERT_EQ(
      baml_sdk::go_json_tests::json_callback_kind(
          [](json) { return nested_json_list(48); }, json{int64_t{1}}),
      std::string("array"));
  BAML_ASSERT_EQ(
      baml_sdk::go_json_tests::json_callback_kind(
          [](json) { return nested_json_object(32); }, json{int64_t{1}}),
      std::string("object"));
  expect_bridge_failure([] {
    baml_sdk::go_json_tests::json_callback_kind(
        [](json) { return nested_json_list(49); }, json{int64_t{1}});
  });
  expect_bridge_failure([] {
    baml_sdk::go_json_tests::json_callback_kind(
        [](json) { return nested_json_object(33); }, json{int64_t{1}});
  });
}
