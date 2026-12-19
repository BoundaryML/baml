#ifndef BAML_ARG_H_
#define BAML_ARG_H_

#include <optional>
#include <stdexcept>
#include <type_traits>
#include <utility>
#include <variant>

namespace baml {

struct unset_t {
  explicit constexpr unset_t() = default;
};
inline constexpr unset_t unset{};

namespace detail {

template <typename T>
struct is_std_optional : std::false_type {};
template <typename U>
struct is_std_optional<std::optional<U>> : std::true_type {};

}

template <typename T>
class arg {
 public:
  arg() = default;
  arg(unset_t) {}

  template <typename U,
            typename = std::enable_if_t<
                std::is_constructible<T, U&&>::value &&
                !std::is_same<std::decay_t<U>, arg>::value &&
                !std::is_same<std::decay_t<U>, unset_t>::value &&
                !(std::is_same<std::decay_t<U>, std::monostate>::value &&
                  detail::is_std_optional<T>::value)>>
  arg(U&& value) : value_(std::in_place, std::forward<U>(value)) {}

  template <typename U = T,
            typename = std::enable_if_t<detail::is_std_optional<U>::value>>
  arg(std::monostate) : value_(std::in_place, std::nullopt) {}

  bool is_unset() const { return !value_.has_value(); }
  bool is_set() const { return value_.has_value(); }

  const T& value() const {
    if (!is_set()) {
      throw std::logic_error("baml::arg::value() called while unset");
    }
    return *value_;
  }

 private:
  std::optional<T> value_;
};

}

#endif
