global BASE_VERSION = "0.11.0";
global NEXT_VERSION = "0.12.0";
global LATEST_VERSION = "0.13.0";
global PROJECT_TOOLCHAIN_IDENTITY = "project-local-toolchain";
global CWD_TOOLCHAIN_IDENTITY = "working-directory-toolchain";
global REINSTALLED_TOOLCHAIN_IDENTITY = "reinstalled-toolchain";
global REPLACEMENT_WRAPPER_IDENTITY = "replacement";
global USER_CONFIG_FILE = "baml/config.toml";
global CHANNEL_STATE_FILE = "baml/state.toml";
global PROJECT_MANIFEST_FILE = "project/baml.toml";

global TELEMETRY_DELIVERY_TEST_LIMIT = baml.time.Duration.from_seconds(5);

global STRESS_PAYLOAD_BYTES = 256 * 1024;
global TELEMETRY_SETTLE_TIMEOUT = baml.time.Duration.from_seconds(15);
global TELEMETRY_POLL_INTERVAL = baml.time.Duration.from_milliseconds(10);
global REPLACEMENT_TEST_TIMEOUT = baml.time.Duration.from_seconds(15);
global REPLACEMENT_POLL_INTERVAL = baml.time.Duration.from_milliseconds(50);
