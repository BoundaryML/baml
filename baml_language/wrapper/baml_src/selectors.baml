type ChannelName = "canary" | "nightly";

type ToolchainKind = "version" | "channel" | "path";

class InvalidToolchainVersion {
    value: string,

    implements baml.ToString {
        function to_string(self) -> string {
            `invalid managed toolchain version ${self.value}`
        }
    }
}

class ManagedVersion {
    value: string,

    function new(value: string) -> Self throws InvalidToolchainVersion {
        // SemVer, including prerelease identifiers and build metadata, e.g.
        // 0.22.3-nightly.20261021.a+build.001. Numeric identifiers cannot have leading zeroes.
        let number = "(0|[1-9][0-9]*)";
        let identifier = "(0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)";
        let pattern = `^${number}\\.${number}\\.${number}(-${identifier}(\\.${identifier})*)?(\\+[0-9A-Za-z-]+(\\.[0-9A-Za-z-]+)*)?$`;
        if (
            !(
                baml.regex.new(pattern) catch (error) {
                    baml.regex.Error => baml.sys.panic(`invalid built-in SemVer pattern: ${error}`),
                }
            )
                .has_match(value)
        ) {
            throw InvalidToolchainVersion { value: value }
        }
        let core = value.split("-")[0].split("+")[0];
        if (
            !core.split(".").every((component) -> bool {
                component.length() <= SEMVER_COMPONENT_MAX_DIGITS
                    && (
                        bigint.parse(component) catch (error) {
                            baml.errors.ParseError => throw InvalidToolchainVersion { value: value },
                        }
                    )
                        <= SEMVER_COMPONENT_MAX
            })
        ) {
            throw InvalidToolchainVersion { value: value }
        }
        ManagedVersion { value: value }
    }

    // SemVer precedence ignores build metadata; release versions outrank prereleases.
    function is_newer_than(self, other: ManagedVersion) -> bool {
        let left = self.value.split("+")[0];
        let right = other.value.split("+")[0];
        let left_core = left.split("-")[0];
        let right_core = right.split("-")[0];
        let a = left_core.split(".");
        let b = right_core.split(".");
        let index = 0;
        while (index < 3) {
            let x = bigint.parse(a[index]);
            let y = bigint.parse(b[index]);
            if (x != y) {
                return x > y;
            }
            index += 1;
        }
        let left_pre = left.slice(left_core.length(), left.length());
        let right_pre = right.slice(right_core.length(), right.length());
        if (left_pre == "" || right_pre == "") {
            return left_pre == "" && right_pre != "";
        }
        let a = left_pre.slice(1, left_pre.length()).split(".");
        let b = right_pre.slice(1, right_pre.length()).split(".");
        let index = 0;
        while (index < a.length() && index < b.length()) {
            let x = a[index];
            let y = b[index];
            if (x != y) {
                let number = baml.regex.new("^[0-9]+$");
                let x_numeric = number.has_match(x);
                let y_numeric = number.has_match(y);
                if (x_numeric && y_numeric) {
                    return bigint.parse(x) > bigint.parse(y);
                }
                if (x_numeric != y_numeric) {
                    return !x_numeric;
                }
                return x > y;
            }
            index += 1;
        }
        a.length() > b.length()
    }

    implements baml.ToString {
        function to_string(self) -> string {
            self.value
        }
    }
}

const SEMVER_COMPONENT_MAX = 18446744073709551615n;
const SEMVER_COMPONENT_MAX_DIGITS = 20;
const CHANNEL_NAMES: ChannelName[] = ["canary", "nightly"];

// The behavior lives on each selector, so adding a kind does not add branches
// to installation, update, and freshness dispatchers.
interface ToolchainSelector requires baml.ToString {
    function kind(self) -> ToolchainKind throws never;
    function ensure_installed(
        self,
        source: string,
        telemetry: WrapperTelemetry?,
    ) -> string throws WrapperFailure;
    function update(self, telemetry: WrapperTelemetry?) -> null throws WrapperFailure;
    function warn_if_outdated(self) -> bool throws never {
        false
    }
    function refresh_channel(self) -> null throws never {
        null
    }
}

class VersionSelector {
    value: string,

    function new(value: string) -> Self throws InvalidToolchainVersion {
        VersionSelector { value: ManagedVersion.new(value).value }
    }

    implements baml.ToString {
        function to_string(self) -> string {
            self.value
        }
    }

    implements ToolchainSelector {
        function kind(self) -> ToolchainKind {
            "version"
        }

        function ensure_installed(self, source: string, telemetry: WrapperTelemetry?) -> string {
            if (!installation_present(self.value)) {
                ReleaseStore.new().install(self.value, false, false, false, telemetry = telemetry);
            }
            verify_managed(self.value);
            `${toolchains()}/${self.value}/bin/${cli_name()}`
        }

        function update(self, telemetry: WrapperTelemetry?) -> null {
            baml.io.eprintln(
                `active selector ${self.value} is an exact version and does not advance automatically`,
            );
            null
        }
    }
}

class ChannelSelector {
    value: ChannelName,

    implements baml.ToString {
        function to_string(self) -> string {
            self.value
        }
    }

    implements ToolchainSelector {
        function kind(self) -> ToolchainKind {
            "channel"
        }

        function ensure_installed(self, source: string, telemetry: WrapperTelemetry?) -> string {
            let concrete = ChannelState.new().recorded(self.value)
                ?? ReleaseStore.new().install(self.value, true, false, false, telemetry = telemetry);
            if (!installation_present(concrete)) {
                ChannelState.new().validate();
                ReleaseStore.new().install(concrete, false, false, false, telemetry = telemetry);
            }
            verify_managed(concrete);
            `${toolchains()}/${concrete}/bin/${cli_name()}`
        }

        function update(self, telemetry: WrapperTelemetry?) -> null {
            ReleaseStore.new().install(self.value, true, false, true, telemetry = telemetry);
            null
        }

        function warn_if_outdated(self) -> bool {
            self.warn_if_outdated_impl(
                $trace = trace.span(inputs = false, output = false, error = false),
            ) catch (error) {
                WrapperFailure => {
                    record_wrapper_error(
                        "freshness",
                        wrapper_error_category(error, $trace = trace.hidden()),
                        "recovered",
                        $trace = trace.hidden(),
                    );
                    false
                }
            }
        }

        function refresh_channel(self) -> null {
            self.refresh_channel_impl(
                $trace = trace.span(inputs = false, output = false, error = false),
            ) catch (error) {
                WrapperFailure => {
                    record_wrapper_error(
                        "refresh",
                        wrapper_error_category(error, $trace = trace.hidden()),
                        "recovered",
                        $trace = trace.hidden(),
                    );
                    null
                }
            }
        }
    }

    function warn_if_outdated_impl(self) -> bool {
        let current = ChannelState.new().recorded(self.value);
        let path = `${ReleaseStore.new().cache}/${self.value}.json`;
        if (current == null || !baml.fs.exists(path)) {
            return false;
        }
        let cached = baml.json.decode<ToolchainManifest>(baml.fs.read(path));
        version(cached.version);
        if (cached.channel == self.value && cached.version != current) {
            baml.io.eprintln(
                `warning: Your version of baml for toolchain: ${self.value} is outdated. Update it with baml toolchain update.`,
            );
            return true;
        }
        false
    }

    function refresh_channel_impl(self) -> null {
        passive_refresh(self.value, () -> null {
            ReleaseStore.new().manifest(
                self.value,
                true,
                timeout_seconds = PASSIVE_REFRESH_TIMEOUT_SECONDS,
            );
            null
        });

        null
    }
}

class PathSelector {
    value: string,

    implements baml.ToString {
        function to_string(self) -> string {
            self.value
        }
    }

    implements ToolchainSelector {
        function kind(self) -> ToolchainKind {
            "path"
        }

        function ensure_installed(self, source: string, telemetry: WrapperTelemetry?) -> string {
            verify_local(self.value, source);
            self.value
        }

        function update(self, telemetry: WrapperTelemetry?) -> null {
            baml.io.eprintln(
                `active selector ${self.value} is a local path and does not advance automatically`,
            );
            null
        }
    }
}

const CHANNEL_REFRESH_INTERVAL = baml.time.Duration.from_hours(24);
const PASSIVE_REFRESH_TIMEOUT_SECONDS = 5;
