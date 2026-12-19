#include <baml_sdk.h>

#include <cstdint>
#include <optional>
#include <type_traits>
#include <utility>

namespace {

template <typename... Args>
constexpr auto ProbeInvocable(int)
    -> decltype(baml_sdk::optional_args_probe(std::declval<Args>()...),
                bool()) {
  return true;
}
template <typename...>
constexpr bool ProbeInvocable(...) {
  return false;
}

template <typename T, typename = void>
struct has_set_opt1 : std::false_type {};
template <typename T>
struct has_set_opt1<
    T, std::void_t<decltype(std::declval<T>().set_opt1(int64_t{1}))>>
    : std::true_type {};

template <typename T, typename = void>
struct has_set_opt3 : std::false_type {};
template <typename T>
struct has_set_opt3<
    T, std::void_t<decltype(std::declval<T>().set_opt3(int64_t{1}))>>
    : std::true_type {};

static_assert(
    ProbeInvocable<int64_t>(0),
    "optional_args_probe(x) must be callable with the required arg alone");
static_assert(ProbeInvocable<int64_t, baml_sdk::optional_args_probe_opts>(0),
              "optional_args_probe(x, opts) must be callable");
static_assert(has_set_opt1<baml_sdk::optional_args_probe_opts>::value,
              "opts must expose set_opt1");

static_assert(
    !ProbeInvocable<>(0),
    "optional_args_probe() without the required arg must not compile");

static_assert(!ProbeInvocable<int64_t, int>(0),
              "a positional value must not convert to the opts struct");

static_assert(!has_set_opt3<baml_sdk::optional_args_probe_opts>::value,
              "opts must not expose a setter for an undeclared optional");

static_assert(!ProbeInvocable<const char*>(0),
              "a string must not convert to the int-typed required arg");

static_assert(!std::is_constructible<::baml::arg<std::optional<int64_t>>,
                                     const char*>::value,
              "a string must not convert to an int-typed optional arg");

}
