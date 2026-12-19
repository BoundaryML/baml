#include <baml_sdk.h>
#include <baml_test.h>

#include <chrono>
#include <future>
#include <thread>

namespace throws_test = baml_sdk::throws_test;

BAML_TEST(cancellation_sync_call_returns_none) { throws_test::SleepMs(1); }

BAML_TEST(cancellation_async_call_returns_none) {
  throws_test::SleepMs_async(1).get();
}

BAML_TEST(cancellation_async_cancel_via_future_cancel) {
  const auto start = std::chrono::steady_clock::now();
  auto fut = throws_test::SleepMs_async(2000);
  std::this_thread::sleep_for(std::chrono::milliseconds(50));
  BAML_ASSERT(fut.cancel());
  bool cancelled = false;
  try {
    fut.get();
  } catch (const baml::cancelled&) {
    cancelled = true;
  }
  BAML_ASSERT(cancelled);
  const auto elapsed = std::chrono::steady_clock::now() - start;
  BAML_ASSERT(elapsed < std::chrono::milliseconds(500));
}

BAML_TEST(cancellation_future_wait_then_get) {
  auto fut = throws_test::SleepMs_async(1);
  BAML_ASSERT(fut.valid());
  BAML_ASSERT(fut.wait_for(std::chrono::seconds(30)) ==
              std::future_status::ready);
  fut.get();
  BAML_ASSERT(!fut.valid());
}

BAML_TEST(cancellation_future_second_get_throws_future_error) {
  auto fut = throws_test::SleepMs_async(1);
  (void)fut.get();
  bool threw = false;
  try {
    (void)fut.get();
  } catch (const std::future_error&) {
    threw = true;
  }
  BAML_ASSERT(threw);
}

BAML_TEST(cancellation_future_wait_for_times_out_while_in_flight) {
  auto fut = throws_test::SleepMs_async(2000);
  BAML_ASSERT(fut.wait_for(std::chrono::milliseconds(1)) ==
              std::future_status::timeout);
  BAML_ASSERT(fut.cancel());
  bool cancelled = false;
  try {
    fut.get();
  } catch (const baml::cancelled&) {
    cancelled = true;
  }
  BAML_ASSERT(cancelled);
}

BAML_TEST(cancellation_future_destruction_detaches) {
  (void)throws_test::SleepMs_async(1);
  throws_test::SleepMs(1);
}
