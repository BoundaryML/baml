#ifndef BAML_BIGINT_H_
#define BAML_BIGINT_H_

#include <ostream>
#include <string>
#include <utility>

namespace baml {

class bigint {
 public:
  explicit bigint(std::string value) : value_(std::move(value)) {}
  explicit bigint(const char* value) : value_(value) {}

  const std::string& str() const noexcept { return value_; }

  friend bool operator==(const bigint& lhs, const bigint& rhs) {
    return lhs.value_ == rhs.value_;
  }
  friend bool operator!=(const bigint& lhs, const bigint& rhs) {
    return !(lhs == rhs);
  }
  friend std::ostream& operator<<(std::ostream& out, const bigint& value) {
    return out << value.value_;
  }

 private:
  std::string value_;
};

}

#endif
