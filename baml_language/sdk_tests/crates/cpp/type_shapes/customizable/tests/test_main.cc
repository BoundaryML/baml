#include <baml_sdk.h>
#include <baml_test.h>

BAML_TEST(main_root_foo_reachable) {
  (void)sizeof(baml_sdk::Foo);
  BAML_ASSERT(true);
}

BAML_TEST(main_lorem_resume_reachable) {
  (void)sizeof(baml_sdk::lorem::Resume);
  BAML_ASSERT(true);
}

BAML_TEST(main_deep_namespace_thing_reachable) {
  (void)sizeof(baml_sdk::a::b::Thing);
  BAML_ASSERT(true);
}

BAML_TEST(main_all_namespaces_reachable) {
  (void)sizeof(baml_sdk::primitives::Primitives);
  (void)sizeof(baml_sdk::enums::Enums);
  (void)sizeof(baml_sdk::literals::Literals);
  (void)sizeof(baml_sdk::class_refs::Inner);
  (void)sizeof(baml_sdk::aliases::StringList);
  (void)sizeof(baml_sdk::optional::Resume);
  (void)&baml_sdk::lists::round_trip_ints;
  (void)sizeof(baml_sdk::maps::Resume);
  (void)sizeof(baml_sdk::unions::T);
  (void)sizeof(baml_sdk::recursion::A);
  (void)sizeof(baml_sdk::forward_refs::Node);
  (void)sizeof(baml_sdk::complex_models::AuditEvent);
  BAML_ASSERT(true);
}

BAML_TEST_MAIN()
