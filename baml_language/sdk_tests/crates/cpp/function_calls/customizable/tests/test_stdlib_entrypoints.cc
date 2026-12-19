#include <baml_sdk.h>
#include <baml_test.h>

#include <fstream>
#include <sstream>
#include <string>
#include <vector>

static std::string GeneratedSdkFile(const std::string& rel_path) {
  std::ifstream in(rel_path);
  if (!in) {
    return std::string();
  }
  std::ostringstream buf;
  buf << in.rdbuf();
  return buf.str();
}

BAML_TEST(stdlib_entrypoints_native_argv_callable_as_entry_point) {
  const std::vector<std::string> args = baml_sdk::baml::sys::argv();
  BAML_ASSERT(args == baml_sdk::baml::sys::argv());
}

BAML_TEST(stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point) {
  BAML_ASSERT(baml_sdk::baml::fs::exists(".") == true);
}

BAML_TEST(
    stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points) {
  const char* files[] = {
      "baml_sdk/include/baml_sdk.h",
      "baml_sdk/src/bindings.cc",
  };
  const char* forbidden[] = {
      "\"log.info\"",  "\"log.debug\"",        "\"log.warn\"",
      "\"log.error\"", "\"baml.events.send\"", "namespace log {",
  };
  bool saw_any_file = false;
  for (const char* file : files) {
    const std::string contents = GeneratedSdkFile(file);
    if (contents.empty()) {
      continue;
    }
    saw_any_file = true;
    for (const char* snippet : forbidden) {
      BAML_ASSERT(contents.find(snippet) == std::string::npos);
    }
  }
  BAML_ASSERT(saw_any_file);
}
