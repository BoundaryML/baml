#include <baml_sdk.h>
#include <baml_test.h>

#include <string>
#include <type_traits>
#include <vector>

namespace aliases = baml_sdk::aliases;
using aliases::AliasContainer;
using aliases::MaybeRec;
using aliases::RecList;
using RecChildren = std::vector<baml::box<RecList>>;

BAML_TEST(aliases_round_trip_string_list) {
  static_assert(
      std::is_same<aliases::StringList, std::vector<std::string>>::value,
      "StringList must alias its resolved type");
  const aliases::StringList s = {"a", "b"};
  BAML_ASSERT(aliases::round_trip_string_list(s) == s);
}

BAML_TEST(aliases_round_trip_rec_list) {
  const RecList leaf{int64_t{1}};
  BAML_ASSERT(aliases::round_trip_rec_list(leaf) == leaf);

  const RecList nested{RecChildren{
      baml::box<RecList>(RecList{int64_t{1}}),
      baml::box<RecList>(RecList{RecChildren{
          baml::box<RecList>(RecList{int64_t{2}}),
          baml::box<RecList>(RecList{int64_t{3}}),
      }}),
  }};
  BAML_ASSERT(aliases::round_trip_rec_list(nested) == nested);
}

BAML_TEST(aliases_round_trip_alias_container) {
  const AliasContainer c{
      {"x"},
      RecList{RecChildren{
          baml::box<RecList>(RecList{int64_t{1}}),
          baml::box<RecList>(RecList{RecChildren{
              baml::box<RecList>(RecList{int64_t{2}}),
          }}),
      }},
  };
  BAML_ASSERT(aliases::round_trip_alias_container(c) == c);
}

BAML_TEST(aliases_round_trip_maybe_rec) {
  const MaybeRec none{{}};
  BAML_ASSERT(aliases::round_trip_maybe_rec(none) == none);
  const MaybeRec some{baml::optional_box<RecList>(RecList{int64_t{6}})};
  BAML_ASSERT(aliases::round_trip_maybe_rec(some) == some);
}
