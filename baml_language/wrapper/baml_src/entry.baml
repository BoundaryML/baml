function fail(message: string) -> never throws baml.errors.InvalidArgument {
    throw baml.errors.InvalidArgument { message: message }
}

/// Parameterless packed entry point owns its complete argv. The pack host adds
/// the entry identifier at argv[1]; forward every subsequent token unchanged.
function error_message(error: unknown) -> string {
    match (error) {
        baml.errors.InvalidArgument { message }
            | baml.errors.Io { message }
            | baml.errors.ParseError { message }
            | baml.toml.ParseError { message }
            | baml.json.DecodeError { message }
            | baml.json.SerializationError { message }
            | baml.errors.Timeout { message } =>
        {
            message
        },
        _ => error.to_string(),
    }
}

// Exit statuses, as the toolchain's CLI uses them.
const EXIT_FAILURE = 1;

const EXIT_USAGE = 2;

function main() -> void throws never {
    let argv = baml.sys.argv();
    let args = argv.slice(2, argv.length());
    let telemetry: WrapperTelemetry? = null;
    let flush_executable: string? = null;
    let internal_helper = args == [FLUSH_TELEMETRY_COMMAND] || args.at(0) == "--replace";
    if (!internal_helper) {
        let directory = baml.sys.current_dir() catch (error) {
            _ => ""
        };
        telemetry = WrapperTelemetry.begin(args, directory);
    }
    defer {
        // A rejected drain must retain its queue for a later invocation, without
        // scheduling another helper that immediately retries the same rejection.
        if (!internal_helper) { WrapperTelemetry.finish(telemetry, executable = flush_executable); }
    }
    // Keep canonical command context and outcomes without value snapshots.
    // Helpers must not inherit a foreground command label.
    flush_executable
        = dispatch(
            telemetry,
            $trace = trace.span(inputs = false, output = false, error = false).context(
                metadata = {
                    "command": if (internal_helper) {
                        null
                    } else {
                        WrapperCli.command_name(args)
                    },
                },
            ),
        ) catch (error) {
            _ => {
                // Dispatch context has unwound; restore only its bounded command
                // label while preserving any parent version/caller context.
                record_wrapper_error(
                    "dispatch",
                    wrapper_error_category(error, $trace = trace.hidden()),
                    "terminal",
                    $trace = trace.hidden().context(
                        metadata = {
                            "command": if (internal_helper) {
                                null
                            } else {
                                WrapperCli.command_name(args)
                            },
                        },
                    ),
                );
                telemetry_event(telemetry, "wrapper_unhandled_error", fields = { "event_kind": "unhandled_error" });
                baml.io.eprintln(`error: ${error_message(error)}`);
                baml.sys.exit(
                    if (error is root.clap.Error) {
                        EXIT_USAGE
                    } else {
                        EXIT_FAILURE
                    },
                )
            },
        };
    baml.sys.exit(0);
}

// Self-update returns a copy safe for deferred telemetry delivery.
function dispatch(telemetry: WrapperTelemetry?) -> string? {
    let argv = baml.sys.argv();
    let forwarded = argv.slice(2, argv.length());
    if (forwarded == [FLUSH_TELEMETRY_COMMAND]) {
        TelemetryQueue.new().drain();
        return null;
    }
    if (forwarded.at(0) == "--replace") {
        WrapperUpdater.replace(forwarded.slice(1, forwarded.length()));
        return null;
    }
    let parsed = WrapperInvocation.parse(
        forwarded,
        $trace = trace.span(inputs = false, output = false, error = false),
    ) catch (error) {
        _ => {
            record_wrapper_error(
                "parse",
                wrapper_error_category(error, $trace = trace.hidden()),
                "propagated",
                $trace = trace.hidden(),
            );
            throw error;
        }
    };
    let invocation = match (parsed) {
        let display: root.clap.Error => {
            baml.io.println(display.message);
            return null;
        },
        let invocation: WrapperInvocation => invocation,
    };
    invocation.telemetry = telemetry;
    let matches = invocation.matches;
    match (matches.sub) {
        null => {
            if (!matches.get_flag("version")) {
                baml.io.println(ROOT_HELP);
                return null;
            }
            // Forward the spelling the user typed: the CLI answers to both.
            invocation.print_version(
                forwarded.find((arg) -> bool {
                    arg == "-V"
                })
                    ?? "--version",
            );
            null
        },
        let sub: root.clap.SubCommand => {
            if (sub.matches.is_external()) {
                let names = sub.matches.external_args();
                // Help for a command of the CLI's is the CLI's to print.
                if (sub.name != "help" || (names && !WRAPPER_COMMANDS.includes(names[0]))) {
                    return invocation.launch(forwarded);
                }
                baml.io.println(WrapperCli.help_for(names));
                return null;
            }
            if (sub.name == "self-update") {
                WrapperCli.output_format(sub.matches);
                return WrapperUpdater.update(
                    telemetry = invocation.telemetry,
                    $trace = trace.span(inputs = false, output = false, error = false),
                );
            }
            match (sub.matches.sub) {
                // `baml toolchain` or `baml self` alone: say what it can do.
                null => {
                    baml.io.println(WrapperCli.help_for([sub.name]));
                    null
                },
                let action: root.clap.SubCommand => {
                    // Reject a format the wrapper does not have before acting.
                    WrapperCli.output_format(action.matches);
                    match (sub.name) {
                        "toolchain" => {
                            let command = management_command(
                                action.name,
                                action.matches,
                                $trace = trace.span(inputs = false, output = false, error = false),
                            ) catch (error) {
                                _ => {
                                    record_wrapper_error(
                                        "management_command",
                                        wrapper_error_category(error, $trace = trace.hidden()),
                                        "propagated",
                                        $trace = trace.hidden(),
                                    );
                                    throw error;
                                }
                            };
                            invocation.manage(command)
                        },
                        _ => {
                            WrapperUpdater.update(
                                telemetry = invocation.telemetry,
                                $trace = trace.span(inputs = false, output = false, error = false),
                            )
                        },
                    }
                },
            }
        },
    }
}

// Keep the child result before sys.exit unwinds dispatch as cancellation. Standard
// streams still inherit; expose only status to the recording boundary.
function run_toolchain(binary: string, args: string[]) -> baml.sys.ProcessExit {
    // Let the selected CLI handle termination and finish its own cleanup.
    let result = baml.sys.run(
        binary,
        args = args,
        env = { "BAML_CLI_ALLOW_DIRECT": "1" },
        forward_signals = true,
    ) catch (error) {
        _ => {
            record_wrapper_error(
                "child_launch",
                wrapper_error_category(error, $trace = trace.hidden()),
                "propagated",
                $trace = trace.hidden(),
            );
            throw error;
        }
    };
    baml.sys.ProcessExit { exit_code: result.exit_code, signal: result.signal }
}

function describe_selector(value: string) -> string {
    if (channel(value)) {
        let active = ChannelState.new().recorded(value) catch (error) {
            WrapperFailure => null
        };
        if let active: string = active {
            return `${value} (${active})`;
        }
    }
    value
}

function previous_selector(original: string, global: bool) -> string {
    let doc = baml.toml.Table.parse(original);
    if (global) {
        if let defaults: baml.toml.Table = table_at(doc, "default", config_path()) {
            return describe_selector(string_at(defaults, "selector", config_path()) ?? "canary");
        }
        return describe_selector("canary");
    }
    if let toolchain: baml.toml.Table = table_at(doc, "toolchain", "baml.toml") {
        for (let key in ["version", "channel", "path"]) {
            if let value: string = string_at(toolchain, key, "baml.toml") {
                return describe_selector(value);
            }
        }
    }
    "not set"
}
