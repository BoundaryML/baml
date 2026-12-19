#ifndef BAML_LIT_H_
#define BAML_LIT_H_

#include <cstddef>
#include <cstdint>
#include <string_view>
#include <type_traits>
#include <utility>

namespace baml {
namespace detail {

enum class lit_shape { invalid, string, integer, boolean, enumeration };

template <class... Ts>
struct lit_head;
template <class T, class... Rest>
struct lit_head<T, Rest...> {
  using type = T;
};

template <class... Ts>
constexpr lit_shape lit_shape_of() {
  if constexpr ((std::is_same<Ts, char>::value && ...)) {
    return lit_shape::string;
  } else if constexpr (sizeof...(Ts) == 1) {
    using T = typename lit_head<Ts...>::type;
    if (std::is_same<T, int64_t>::value) return lit_shape::integer;
    if (std::is_same<T, bool>::value) return lit_shape::boolean;
    if (std::is_enum<T>::value) return lit_shape::enumeration;
    return lit_shape::invalid;
  } else {
    return lit_shape::invalid;
  }
}

template <lit_shape S, auto... Vs>
struct lit_base {
  static_assert(
      S != lit_shape::invalid,
      "unsupported baml::lit shape. The four literal spellings: "
      "BAML_LIT(\"...\") for strings; BAML_LIT(n) / baml::int_lit<n> for ints "
      "(a bare lit<1> deduces `int`, not int64_t, which would mint a second "
      "type); BAML_LIT(b) / baml::bool_lit<b> for bools; BAML_LIT(E::V) / "
      "baml::lit<E::V> for enum variants");
};

template <auto... Cs>
struct lit_base<lit_shape::string, Cs...> {
  static constexpr char chars[] = {static_cast<char>(Cs)..., '\0'};
  static constexpr std::string_view value{chars, sizeof...(Cs)};
  constexpr operator std::string_view() const { return value; }
};

template <auto V>
struct lit_base<lit_shape::integer, V> {
  static constexpr int64_t value = V;
  constexpr operator int64_t() const { return value; }
};

template <auto V>
struct lit_base<lit_shape::boolean, V> {
  static constexpr bool value = V;
  constexpr operator bool() const { return value; }
};

template <auto V>
struct lit_base<lit_shape::enumeration, V> {
  static constexpr decltype(V) value = V;
  constexpr operator decltype(V)() const { return value; }
};

}

template <auto... Vs>
struct lit : detail::lit_base<detail::lit_shape_of<decltype(Vs)...>(), Vs...> {
  friend constexpr bool operator==(lit, lit) { return true; }
  friend constexpr bool operator!=(lit, lit) { return false; }
};

template <int64_t V>
using int_lit = lit<V>;

template <bool V>
using bool_lit = lit<V>;

namespace detail {

template <class T>
struct is_lit : std::false_type {};
template <auto... Vs>
struct is_lit<lit<Vs...>> : std::true_type {};

template <std::size_t N, char... Cs>
struct trim_nulls {
  static_assert(N <= sizeof...(Cs) + 1,
                "string literal exceeds BAML_LIT's 256-character cap (name "
                "the type via decltype of the generated function instead)");
  static constexpr char arr[] = {Cs...};
  static constexpr std::size_t length() {
    std::size_t n = 0;
    while (n < sizeof...(Cs) && arr[n] != '\0') ++n;
    return n;
  }
  template <std::size_t... Is>
  static lit<arr[Is]...> pick(std::index_sequence<Is...>);
  using type = decltype(pick(std::make_index_sequence<length()>{}));
};

enum class lit_arg { string, scalar };

template <class T>
constexpr bool lit_scalar_arg_v =
    (std::is_integral<T>::value && !std::is_same<T, bool>::value &&
     !std::is_same<T, char>::value) ||
    std::is_enum<T>::value;

template <std::size_t N>
constexpr lit_arg lit_arg_of(const char (&)[N]) {
  return lit_arg::string;
}
constexpr lit_arg lit_arg_of(bool) { return lit_arg::scalar; }
template <class T, std::enable_if_t<lit_scalar_arg_v<T>, int> = 0>
constexpr lit_arg lit_arg_of(T) {
  return lit_arg::scalar;
}

template <std::size_t N>
constexpr int64_t lit_value_of(const char (&)[N]) {
  return 0;
}
constexpr bool lit_value_of(bool v) { return v; }
template <class T, std::enable_if_t<std::is_integral<T>::value &&
                                        !std::is_same<T, bool>::value &&
                                        !std::is_same<T, char>::value,
                                    int> = 0>
constexpr int64_t lit_value_of(T v) {
  return std::is_signed<T>::value ||
                 static_cast<uint64_t>(v) <= static_cast<uint64_t>(INT64_MAX)
             ? static_cast<int64_t>(v)
             : throw "BAML int literals must be representable in int64_t";
}
template <class T, std::enable_if_t<std::is_enum<T>::value, int> = 0>
constexpr T lit_value_of(T v) {
  return v;
}

template <std::size_t N>
constexpr char lit_char_at(const char (&s)[N], std::size_t i) {
  return i < N ? s[i] : '\0';
}
template <class T, std::enable_if_t<!std::is_array<T>::value, int> = 0>
constexpr char lit_char_at(const T&, std::size_t) {
  return '\0';
}

template <lit_arg K, auto V, std::size_t N, char... Cs>
struct lit_select;
template <auto V, std::size_t N, char... Cs>
struct lit_select<lit_arg::string, V, N, Cs...> : trim_nulls<N, Cs...> {};
template <auto V, std::size_t N, char... Cs>
struct lit_select<lit_arg::scalar, V, N, Cs...> {
  using type = lit<V>;
};

}
}

#define BAML_DETAIL_LIT_CH(s, i) (::baml::detail::lit_char_at((s), (i)))

// clang-format off
#define BAML_DETAIL_LIT_CH8(s, i)                                            \
      BAML_DETAIL_LIT_CH(s, (i) + 0), BAML_DETAIL_LIT_CH(s, (i) + 1),        \
      BAML_DETAIL_LIT_CH(s, (i) + 2), BAML_DETAIL_LIT_CH(s, (i) + 3),        \
      BAML_DETAIL_LIT_CH(s, (i) + 4), BAML_DETAIL_LIT_CH(s, (i) + 5),        \
      BAML_DETAIL_LIT_CH(s, (i) + 6), BAML_DETAIL_LIT_CH(s, (i) + 7)

#define BAML_DETAIL_LIT_CH64(s, i)                                           \
      BAML_DETAIL_LIT_CH8(s, (i) + 0),  BAML_DETAIL_LIT_CH8(s, (i) + 8),     \
      BAML_DETAIL_LIT_CH8(s, (i) + 16), BAML_DETAIL_LIT_CH8(s, (i) + 24),    \
      BAML_DETAIL_LIT_CH8(s, (i) + 32), BAML_DETAIL_LIT_CH8(s, (i) + 40),    \
      BAML_DETAIL_LIT_CH8(s, (i) + 48), BAML_DETAIL_LIT_CH8(s, (i) + 56)

#define BAML_LIT(s)                                                          \
  ::baml::detail::lit_select<::baml::detail::lit_arg_of(s),                     \
      ::baml::detail::lit_value_of(s), sizeof(s),                              \
      BAML_DETAIL_LIT_CH64(s, 0),   BAML_DETAIL_LIT_CH64(s, 64),             \
      BAML_DETAIL_LIT_CH64(s, 128), BAML_DETAIL_LIT_CH64(s, 192)>::type
// clang-format on

#endif
