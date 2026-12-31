// Delivery outcomes distinguish an HTTP rejection from an unavailable host.
// The latter stops the backlog drain; both retain their queue file for retry.
enum TelemetryDelivery {
    Delivered,
    Rejected,
    Unavailable,
}

global TELEMETRY_REQUEST_TIMEOUT = baml.time.Duration.from_seconds(2);
global TELEMETRY_DRAIN_LOCK_TIMEOUT = baml.time.Duration.from_seconds(5);
global TELEMETRY_QUEUE_TTL = baml.time.Duration.from_hours(24);
global TELEMETRY_ORPHAN_AGE = baml.time.Duration.from_minutes(30);
global TELEMETRY_QUEUE_DIRECTORY = "wrapper-telemetry";
global TELEMETRY_CONFIG_FILE = "wrapper-telemetry.toml";
global FLUSH_TELEMETRY_COMMAND = "__flush-wrapper-telemetry";
global TELEMETRY_DISABLED_VALUES = ["0", "false", "no", "off"];

class TelemetryQueue {
    directory: string,

    function new() -> Self {
        TelemetryQueue {
            directory: `${baml_home()}/${TELEMETRY_QUEUE_DIRECTORY}`,
        }
    }

    function drain(self) -> null {
        self.drain_impl() catch (error) {
            _ => null,
        }
    }

    function drain_impl(self) -> null {
        if (!baml.fs.exists(self.directory)) {
            return null;
        }
        // Helpers retry contention so a concurrent invocation's newly sealed
        // file is not stranded after the current owner's directory scan.
        own started = baml.time.Instant.now();
        own handle = try_lock(`${baml_home()}/.wrapper-telemetry-drain.lock`);
        if (handle == null) {
            baml.io.eprintln("waiting for wrapper telemetry drain lock") catch (error) {
                _ => null,
            };
        }
        while (
            handle == null
                && started.elapsed().to_milliseconds()
                    < TELEMETRY_DRAIN_LOCK_TIMEOUT.to_milliseconds()
        ) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            handle = try_lock(`${baml_home()}/.wrapper-telemetry-drain.lock`);
        }
        own lock = match (handle) {
            own file: baml.fs.Lock => file,
            null => {
                return null;
            },
        };
        defer {
            lock.close();
        }
        own disabled = WrapperTelemetryConfig.disabled_for_delivery();
        for (
            own entry in baml.fs.read_dir(self.directory).filter((entry) -> bool {
                telemetry_queue_name(entry.name) && !entry.is_dir
            })
        ) {
            self.sweep(entry.name, disabled) catch (error) {
                baml.errors.Io => null,
            };
        }
        if (disabled) {
            return null;
        }
        for (
            own entry in baml.fs.read_dir(self.directory).filter((entry) -> bool {
                entry.name.starts_with("sealed_") && !entry.is_dir
            })
        ) {
            own outcome = self.deliver(entry.name) catch (error) {
                baml.errors.Io => TelemetryDelivery.Rejected,
            };
            match (outcome) {
                TelemetryDelivery.Unavailable => {
                    break;
                },
                TelemetryDelivery.Delivered | TelemetryDelivery.Rejected => {},
            }
        }
        null
    }

    function sweep(self, name: string, disabled: bool) -> null {
        own path = `${self.directory}/${name}`;
        if (disabled) {
            baml.fs.remove(path);
            return null;
        }
        if own modified: int = baml.fs.metadata(path).modified_ms {
            own age = baml.time.Instant.from_timestamp_milliseconds(
                bigint.parse(modified.to_string()),
            )
            .elapsed();
            if (age.to_milliseconds() > TELEMETRY_QUEUE_TTL.to_milliseconds()) {
                baml.fs.remove(path);
                return null;
            } else if (
                age.to_milliseconds() > TELEMETRY_ORPHAN_AGE.to_milliseconds()
                    && name.starts_with("live_")
            ) {
                baml.fs.rename(
                    path,
                    `${self.directory}/sealed_${name.slice(5, name.length())}`,
                );
            }
        }
        if (name.starts_with("sending_")) {
            // The drain lock is held, so this claim has no live owner, even without a timestamp.
            baml.fs.rename(path, `${self.directory}/sealed_recovered_${name}`);
        }
        null
    }

    function deliver(self, name: string) -> TelemetryDelivery {
        own original = `${self.directory}/${name}`;
        own claimed = `${self.directory}/sending_${baml.sys.pid()}_${name}`;
        baml.fs.rename(original, claimed);
        defer {
            if (baml.fs.exists(claimed)) {
                baml.fs.rename(claimed, original);
            }
        }
        own outcome = self.send_file(claimed) catch (error) {
            baml.errors.Io | baml.errors.Timeout => TelemetryDelivery.Unavailable,
        };
        match (outcome) {
            TelemetryDelivery.Delivered => {
                baml.fs.remove(claimed);
            },
            TelemetryDelivery.Rejected | TelemetryDelivery.Unavailable => {},
        }
        outcome
    }

    function send_file(self, path: string) -> TelemetryDelivery {
        own host = baml.env.get("BAML_WRAPPER_TELEMETRY_HOST") ?? telemetry_default_host();
        ensure(
            secure_url(host),
            "telemetry host must use HTTPS or loopback HTTP",
        );
        while (host.ends_with("/")) {
            host = host.slice(0, host.length() - 1);
        }
        own text = baml.fs.read(path) catch (error) {
            baml.errors.Io => {
                return TelemetryDelivery.Rejected;
            },
        };
        own lines = text.split("\n").filter((line) -> bool {
            line.trim() != ""
        });
        own remaining = lines.length();
        for (own line in lines) {
            remaining -= 1;
            own valid = baml.json.decode<baml.json.json>(line) catch (error) {
                baml.json.ParseError | baml.json.DecodeError => {
                    continue;
                },
            };
            if (valid == null) {
                continue;
            }
            if (WrapperTelemetryConfig.disabled_for_delivery()) {
                return TelemetryDelivery.Delivered;
            }
            own request = baml.http.Request.from_url(`${host}/capture/`)
                .set_method("POST")
                .set_headers({ "content-type": "application/json" })
                .set_body(line)
                .set_timeout(TELEMETRY_REQUEST_TIMEOUT);
            own response = baml.http.send(request);
            discard_response_body(response);
            if (!response.ok()) {
                return TelemetryDelivery.Rejected;
            }
            write_atomic(
                path,
                lines
                    .slice(lines.length() - remaining, lines.length())
                    .join("\n"),
            );
        }
        TelemetryDelivery.Delivered
    }
}
