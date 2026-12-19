#include <baml_sdk.h>
#include <baml_test.h>

#include <any>
#include <array>
#include <chrono>
#include <cstdint>
#include <functional>
#include <string>
#include <vector>

namespace {

baml::detail::host_value_registry& registry() {
  return baml::detail::host_value_registry::instance();
}

baml::detail::pb::InboundValue probe(const baml::host_value& value) {
  baml::detail::pb::InboundValue sent;
  baml::codec<baml::host_value>::encode(sent, value);
  return sent;
}

bool released_by_the_engine(uint64_t key) {
  const auto deadline =
      std::chrono::steady_clock::now() + std::chrono::seconds(5);
  do {
    baml_sdk::baml::sys::collect_garbage();
    if (registry().count(key) == 0) return true;
  } while (std::chrono::steady_clock::now() < deadline);
  return false;
}

}

BAML_TEST(host_values_round_trip_as_the_same_value) {
  const baml::host_value sent(std::string("mine"));
  const baml::host_value back =
      baml_sdk::host_value_tests::echo_host_value(sent);
  BAML_ASSERT_EQ(std::any_cast<std::string>(back.value()), std::string("mine"));
  BAML_ASSERT(back == sent);
  BAML_ASSERT(!(back == baml::host_value(std::string("mine"))));
}

BAML_TEST(host_values_come_back_inside_a_list) {
  const baml::host_value sent(7);
  const std::vector<baml::host_value> back =
      baml_sdk::host_value_tests::twice_host_value(sent);
  BAML_ASSERT_EQ(back.size(), std::size_t{2});
  for (const auto& value : back) BAML_ASSERT(value == sent);
}

BAML_TEST(host_values_sent_twice_are_one_value_to_baml) {
  const baml::host_value sent(3);
  BAML_ASSERT(baml_sdk::host_value_tests::same_host_value(sent, sent));
  BAML_ASSERT(
      !baml_sdk::host_value_tests::same_host_value(sent, baml::host_value(3)));
}

BAML_TEST(host_value_back_decodes_after_baml_collects_garbage) {
  const baml::host_value sent(std::string("pinned"));
  baml::detail::pb::InboundValue held = probe(sent);
  const uint64_t key = held.handle().key();
  auto pending = baml_sdk::host_value_tests::echo_host_value_async(sent);
  pending.wait();
  baml::detail::release_input_value(held);
  baml_sdk::baml::sys::collect_garbage();
  const baml::host_value back = pending.get();
  BAML_ASSERT(back == sent);
  BAML_ASSERT(baml_sdk::host_value_tests::echo_host_value(back) == sent);
  BAML_ASSERT(released_by_the_engine(key));
  BAML_ASSERT(!registry().find_value(key));
  BAML_ASSERT(baml_sdk::host_value_tests::echo_host_value(sent) == back);
}

BAML_TEST(host_values_of_a_rolled_back_call_give_back_only_its_references) {
  const baml::host_value value(std::string("held"));
  baml::detail::pb::InboundValue held = probe(value);
  const uint64_t key = held.handle().key();
  uint64_t callable_key = 0;
  {
    baml::detail::args_encoder args;
    args.add_arg("value", [&](baml::detail::pb::InboundValue& out) {
      baml::codec<baml::host_value>::encode(out, value);
    });
    baml::detail::pb::BamlOutboundValue received;
    received.mutable_handle_value()->set_key(key);
    received.mutable_handle_value()->set_handle_type(
        baml::detail::pb::HOST_VALUE_OPAQUE);
    args.add_arg("again", [&](baml::detail::pb::InboundValue& out) {
      baml::detail::transcode_outbound_to_inbound(out, received);
    });
    args.add_arg("callable", [&](baml::detail::pb::InboundValue& out) {
      baml::detail::encode_callable(
          out, std::function<int64_t(int64_t)>([](int64_t x) { return x; }),
          std::array<std::string, 1>{{""}}, baml::detail::unknown_baml_ty());
      callable_key = out.handle().key();
    });
    BAML_ASSERT_EQ(registry().count(key), uint64_t{3});
    BAML_ASSERT_EQ(registry().count(callable_key), uint64_t{1});
  }
  BAML_ASSERT_EQ(registry().count(key), uint64_t{1});
  BAML_ASSERT(!registry().find_callable(callable_key));
  baml::detail::release_input_value(held);
  BAML_ASSERT(!registry().find_value(key));
}
