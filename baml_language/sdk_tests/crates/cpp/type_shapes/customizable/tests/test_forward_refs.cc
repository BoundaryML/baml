#include <baml_sdk.h>
#include <baml_test.h>

namespace forward_refs = baml_sdk::forward_refs;
using forward_refs::Other;
using forward_refs::RecList;
using forward_refs::RecListWithOther;
using RecItems = std::vector<baml::box<RecList>>;
using RecWOItems = std::vector<baml::box<RecListWithOther>>;

BAML_TEST(forward_refs_round_trip_other) {
  const Other o{7};
  BAML_ASSERT(forward_refs::round_trip_other(o) == o);
}

BAML_TEST(forward_refs_round_trip_node_symbol_exists) {
  (void)&forward_refs::round_trip_node;
}

BAML_TEST(forward_refs_round_trip_rec_list) {
  const RecList r{RecItems{
      RecList{int64_t{1}},
      RecList{RecItems{RecList{int64_t{2}}, RecList{int64_t{3}}}},
  }};
  BAML_ASSERT(forward_refs::round_trip_rec_list(r) == r);
}

BAML_TEST(forward_refs_round_trip_rec_list_with_other) {
  const RecListWithOther leaf{int64_t{1}};
  BAML_ASSERT(forward_refs::round_trip_rec_list_with_other(leaf) == leaf);

  const RecListWithOther list{
      RecWOItems{RecListWithOther{int64_t{1}}, RecListWithOther{int64_t{2}}}};
  BAML_ASSERT(forward_refs::round_trip_rec_list_with_other(list) == list);
}
