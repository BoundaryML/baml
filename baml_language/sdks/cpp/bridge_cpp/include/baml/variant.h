#ifndef BAML_VARIANT_H_
#define BAML_VARIANT_H_

#include <array>
#include <cstddef>
#include <string_view>
#include <tuple>
#include <utility>
#include <variant>

namespace baml {
namespace detail {

template <class T>
constexpr std::string_view type_name() {
#if defined(_MSC_VER)
  return __FUNCSIG__;
#else
  return __PRETTY_FUNCTION__;
#endif
}

template <std::size_t N>
struct canon_indices {
  std::array<std::size_t, N> idx;
  std::size_t count;
};

template <class... Ts>
constexpr canon_indices<sizeof...(Ts)> sorted_unique_indices() {
  std::array<std::string_view, sizeof...(Ts)> names{type_name<Ts>()...};
  std::array<std::size_t, sizeof...(Ts)> idx{};
  for (std::size_t i = 0; i < idx.size(); ++i) idx[i] = i;
  for (std::size_t i = 1; i < idx.size(); ++i)
    for (std::size_t j = i; j > 0 && names[idx[j]] < names[idx[j - 1]]; --j) {
      std::size_t tmp = idx[j];
      idx[j] = idx[j - 1];
      idx[j - 1] = tmp;
    }
  std::size_t count = 0;
  for (std::size_t i = 0; i < idx.size(); ++i)
    if (i == 0 || names[idx[i]] != names[idx[i - 1]]) idx[count++] = idx[i];
  return {idx, count};
}

template <class... Ts>
struct canon_sort {
  static constexpr canon_indices<sizeof...(Ts)> canon =
      sorted_unique_indices<Ts...>();
  using source_types = std::tuple<Ts...>;
  template <std::size_t I>
  using canonical_type = std::tuple_element_t<canon.idx[I], source_types>;
  template <std::size_t... Is>
  static std::variant<canonical_type<Is>...> helper(std::index_sequence<Is...>);
  using type = decltype(helper(std::make_index_sequence<canon.count>{}));
};

}

template <class... Ts>
using variant = typename detail::canon_sort<Ts...>::type;

namespace detail {

template <class... Fs>
struct overloaded : Fs... {
  using Fs::operator()...;
};
template <class... Fs>
overloaded(Fs...) -> overloaded<Fs...>;

}

template <class V, class... Fs>
decltype(auto) match(V&& v, Fs&&... fs) {
  return std::visit(detail::overloaded{std::forward<Fs>(fs)...},
                    std::forward<V>(v));
}

}

#endif
