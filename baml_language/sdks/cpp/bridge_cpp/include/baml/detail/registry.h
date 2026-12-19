#ifndef BAML_DETAIL_REGISTRY_H_
#define BAML_DETAIL_REGISTRY_H_

#include <baml/detail/loader.h>
#include <baml_cffi.h>

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <utility>
#include <vector>

extern "C" inline void baml_cpp_result_trampoline(uint32_t call_id,
                                                  const int8_t* content,
                                                  size_t length);

namespace baml {
namespace detail {

struct call_state {
  std::mutex mu;
  std::condition_variable cv;
  bool ready = false;
  std::vector<uint8_t> envelope;
  void (*continuation)(void*) = nullptr;
  void* continuation_arg = nullptr;

  void fulfill(const uint8_t* bytes, size_t length) {
    void (*resume)(void*) = nullptr;
    void* resume_arg = nullptr;
    {
      std::lock_guard<std::mutex> lock(mu);
      envelope.assign(bytes, bytes + length);
      ready = true;
      resume = continuation;
      resume_arg = continuation_arg;
    }
    cv.notify_all();
    if (resume != nullptr) {
      resume(resume_arg);
    }
  }

  const std::vector<uint8_t>& wait() {
    std::unique_lock<std::mutex> lock(mu);
    cv.wait(lock, [this] { return ready; });
    return envelope;
  }

  template <class Clock, class Duration>
  bool wait_until(const std::chrono::time_point<Clock, Duration>& deadline) {
    std::unique_lock<std::mutex> lock(mu);
    return cv.wait_until(lock, deadline, [this] { return ready; });
  }
};

class call_registry {
 public:
  struct started {
    uint32_t correlation_id;
    std::shared_ptr<call_state> state;
  };

  static call_registry& instance() {
    static call_registry* registry = new call_registry();
    return *registry;
  }

  started begin() {
    uint32_t id = next_id_.fetch_add(1, std::memory_order_relaxed);
    if (id == 0) {
      id = next_id_.fetch_add(1, std::memory_order_relaxed);
    }
    auto state = std::make_shared<call_state>();
    {
      std::lock_guard<std::mutex> lock(mu_);
      pending_.emplace(id, state);
    }
    return started{id, std::move(state)};
  }

  void complete(uint32_t call_id, const int8_t* content, size_t length) {
    std::shared_ptr<call_state> state;
    {
      std::lock_guard<std::mutex> lock(mu_);
      auto it = pending_.find(call_id);
      if (it == pending_.end()) {
        std::fprintf(stderr, "baml: result for unknown call id %u dropped\n",
                     call_id);
        return;
      }
      state = std::move(it->second);
      pending_.erase(it);
    }
    state->fulfill(reinterpret_cast<const uint8_t*>(content), length);
  }

 private:
  call_registry() { api().register_callback(&baml_cpp_result_trampoline); }

  std::mutex mu_;
  std::unordered_map<uint32_t, std::shared_ptr<call_state>> pending_;
  std::atomic<uint32_t> next_id_{1};
};

}
}

extern "C" inline void baml_cpp_result_trampoline(uint32_t call_id,
                                                  const int8_t* content,
                                                  size_t length) {
  try {
    baml::detail::call_registry::instance().complete(call_id, content, length);
  } catch (...) {
  }
}

#endif
