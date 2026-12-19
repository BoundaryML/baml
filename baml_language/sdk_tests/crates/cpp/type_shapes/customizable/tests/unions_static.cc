#include <baml_sdk.h>

#include <string>
#include <type_traits>
#include <variant>

namespace {

using IntOrString = baml::variant<int64_t, std::string>;

static_assert(std::is_same<baml::variant<int64_t, std::string>,
                           baml::variant<std::string, int64_t>>::value,
              "baml::variant must be order-canonical");
static_assert(
    std::is_same<std::optional<baml::variant<int64_t, std::string>>,
                 std::optional<baml::variant<std::string, int64_t>>>::value,
    "canonicalization must hold under std::optional");
static_assert(
    std::is_same<std::vector<baml::variant<int64_t, std::string>>,
                 std::vector<baml::variant<std::string, int64_t>>>::value,
    "canonicalization must hold under std::vector");

static_assert(
    std::is_same<BAML_LIT("draft"), baml::lit<'d', 'r', 'a', 'f', 't'>>::value,
    "BAML_LIT must produce the canonical char pack");
static_assert(std::is_same<BAML_LIT(1), baml::lit<int64_t{1}>>::value,
              "BAML_LIT must normalize ints to int64_t");
static_assert(std::is_same<BAML_LIT(1), baml::int_lit<1>>::value,
              "int_lit must agree with BAML_LIT");
static_assert(std::is_same<baml::variant<BAML_LIT("a"), BAML_LIT("b")>,
                           baml::variant<BAML_LIT("b"), BAML_LIT("a")>>::value,
              "Lit unions must be order-canonical");

static_assert(std::is_same<baml::variant<int64_t, int64_t>,
                           baml::variant<int64_t>>::value,
              "baml::variant must deduplicate repeated alternatives");
static_assert(std::is_same<baml::variant<int64_t, std::string, int64_t>,
                           baml::variant<std::string, int64_t>>::value,
              "deduplication must compose with order canonicalization");

static_assert(
    std::is_same<
        IntOrString,
        std::variant<typename std::variant_alternative<0, IntOrString>::type,
                     typename std::variant_alternative<1, IntOrString>::type>>::
        value,
    "baml::variant must be a plain std::variant instantiation");

const auto int_only = [](int64_t) { return 0; };
using IntOnlyArms = baml::detail::overloaded<std::decay_t<decltype(int_only)>>;
static_assert(std::is_invocable<IntOnlyArms, int64_t>::value,
              "sanity: the int arm must accept int64_t");
static_assert(!std::is_invocable<IntOnlyArms, const std::string&>::value,
              "a match missing the string arm must not compile");

const auto catch_all = [](const auto&) { return 0; };
using WithCatchAll =
    baml::detail::overloaded<std::decay_t<decltype(int_only)>,
                             std::decay_t<decltype(catch_all)>>;
static_assert(std::is_invocable<WithCatchAll, const std::string&>::value,
              "a const auto& arm must catch remaining alternatives");

}
