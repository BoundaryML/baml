#ifndef BAML_FUTURE_H_
#define BAML_FUTURE_H_

#include <baml/codec.h>
#include <baml/detail/loader.h>
#include <baml/detail/registry.h>

#include <chrono>
#include <cstdint>
#include <future>
#include <memory>
#include <mutex>
#include <type_traits>
#include <utility>
#include <variant>

#if defined(__cpp_impl_coroutine) && __has_include(<coroutine>)
#include <coroutine>
#if defined(__cpp_lib_coroutine)
#define BAML_HAS_COROUTINES 1
#endif
#endif

namespace baml {

template <typename T, typename ThrownU = void>
class future {
 public:
  future(std::shared_ptr<detail::call_state> state, uint64_t engine_call_id)
      : state_(std::move(state)), engine_call_id_(engine_call_id) {}
  explicit future(std::shared_ptr<detail::settled_call<T>> settled)
      : state_(std::move(settled)) {}

  future(future&&) noexcept = default;
  future& operator=(future&&) noexcept = default;
  future(const future&) = delete;
  future& operator=(const future&) = delete;

  T get() {
    require_state();
    if (auto* settled = std::get_if<host_call>(&state_)) {
      const host_call taken = std::move(*settled);
      if (taken->thrown) std::rethrow_exception(taken->thrown);
      if constexpr (!std::is_void<T>::value)
        return std::move(*taken->value);
      else
        return;
    }
    const engine_call taken = std::move(std::get<engine_call>(state_));
    return detail::decode_result<T, ThrownU>(taken->wait());
  }

  void wait() const {
    require_state();
    if (const auto* engine = std::get_if<engine_call>(&state_))
      (*engine)->wait();
  }

  template <class Rep, class Period>
  std::future_status wait_for(
      const std::chrono::duration<Rep, Period>& timeout) const {
    return wait_until(std::chrono::steady_clock::now() + timeout);
  }

  template <class Clock, class Duration>
  std::future_status wait_until(
      const std::chrono::time_point<Clock, Duration>& deadline) const {
    require_state();
    const auto* engine = std::get_if<engine_call>(&state_);
    return engine == nullptr || (*engine)->wait_until(deadline)
               ? std::future_status::ready
               : std::future_status::timeout;
  }

  bool valid() const noexcept {
    return std::visit([](const auto& state) { return state != nullptr; },
                      state_);
  }

  bool cancel() {
    const auto* engine = std::get_if<engine_call>(&state_);
    return engine != nullptr && *engine != nullptr &&
           detail::api().cancel_function_call(engine_call_id_) == 0;
  }

  uint64_t call_id() const noexcept { return engine_call_id_; }

#if defined(BAML_HAS_COROUTINES)
  bool await_ready() const {
    require_state();
    const auto* engine = std::get_if<engine_call>(&state_);
    if (engine == nullptr) return true;
    std::lock_guard<std::mutex> lock((*engine)->mu);
    return (*engine)->ready;
  }

  bool await_suspend(std::coroutine_handle<> handle) {
    const auto* engine = std::get_if<engine_call>(&state_);
    if (engine == nullptr) return false;
    std::lock_guard<std::mutex> lock((*engine)->mu);
    if ((*engine)->ready) {
      return false;
    }
    (*engine)->continuation = [](void* address) {
      std::coroutine_handle<>::from_address(address).resume();
    };
    (*engine)->continuation_arg = handle.address();
    return true;
  }

  T await_resume() { return get(); }
#endif

 private:
  using engine_call = std::shared_ptr<detail::call_state>;
  using host_call = std::shared_ptr<detail::settled_call<T>>;

  void require_state() const {
    if (!valid()) {
      throw std::future_error(std::future_errc::no_state);
    }
  }

  std::variant<engine_call, host_call> state_;
  uint64_t engine_call_id_ = 0;
};

}

#endif
