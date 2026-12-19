#ifndef BAML_ERRORS_H_
#define BAML_ERRORS_H_

#include <memory>
#include <stdexcept>
#include <string>
#include <utility>

namespace baml_bridge {
namespace cffi {
namespace v1 {
class InboundValue;
}
}
}

namespace baml {

namespace detail {
struct thrown_value;
}

class error : public std::runtime_error {
 public:
  explicit error(std::string message)
      : error(std::move(message), std::string(), std::string(), nullptr) {}

  error(std::string message, std::string class_name, std::string baml_trace,
        std::shared_ptr<const detail::thrown_value> value)
      : std::runtime_error(Render(message, baml_trace)),
        message_(std::move(message)),
        class_name_(std::move(class_name)),
        baml_trace_(std::move(baml_trace)),
        value_(std::move(value)) {}

  const std::string& message() const { return message_; }
  const std::string& class_name() const { return class_name_; }
  const std::string& baml_trace() const { return baml_trace_; }
  const std::shared_ptr<const detail::thrown_value>& thrown_value() const {
    return value_;
  }

  template <typename T>
  bool is() const;
  template <typename T>
  T get() const;

 private:
  static std::string Render(const std::string& message,
                            const std::string& trace) {
    return trace.empty() ? message : message + "\n" + trace;
  }

  std::string message_;
  std::string class_name_;
  std::string baml_trace_;
  std::shared_ptr<const detail::thrown_value> value_;
};

class bridge_error : public error {
 public:
  explicit bridge_error(std::string message) : error(std::move(message)) {}
};

class panic : public error {
 public:
  using error::error;
};

template <class U>
class thrown : public error {
 public:
  thrown(U thrown, std::string message, std::string class_name,
         std::string baml_trace,
         std::shared_ptr<const detail::thrown_value> thrown_value)
      : error(std::move(message), std::move(class_name), std::move(baml_trace),
              std::move(thrown_value)),
        value(std::move(thrown)) {}

  U value;
};

class cancelled : public panic {
 public:
  using panic::panic;
};

template <typename T>
struct codec;

class host_throw_base : public std::exception {
 public:
  const char* what() const noexcept override {
    return "BAML host-callable typed throw";
  }
  virtual void encode_value(
      ::baml_bridge::cffi::v1::InboundValue& value_msg) const = 0;
};

template <typename T>
class host_throw : public host_throw_base {
 public:
  explicit host_throw(T value) : value(std::move(value)) {}
  void encode_value(
      ::baml_bridge::cffi::v1::InboundValue& value_msg) const override {
    codec<T>::encode(value_msg, value);
  }

  T value;
};

}

#endif
