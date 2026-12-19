#include <baml_sdk.h>
#include <baml_test.h>

BAML_TEST(main_hello_world_returns_literal) {
  BAML_ASSERT(baml_sdk::hello_world() == BAML_LIT("hello world"){});
  BAML_ASSERT(BAML_LIT("hello world")::value == "hello world");
}

BAML_TEST(main_single_required_arg_round_trips) {
  BAML_ASSERT_EQ(baml_sdk::single_required_arg("hi"), std::string("hi"));
}

BAML_TEST_MAIN()
