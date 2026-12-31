function fail(message: string) -> never throws baml.errors.InvalidArgument {
    throw baml.errors.InvalidArgument { message: message };
}

function error_message(error: unknown) -> string {
    match (error) {
        own baml.errors.InvalidArgument { message }
        | baml.errors.Io { message }
        | baml.errors.ParseError { message }
        | baml.toml.ParseError { message }
        | baml.json.DecodeError { message }
        | baml.json.SerializationError { message }
        | baml.errors.Timeout { message } => { message },
        _ => error.to_string(),
    }
}

global EXIT_FAILURE = 1;

global EXIT_USAGE = 2;

function main() -> void throws never {
    own argv = baml.sys.argv();
    own args = argv.slice(1, argv.length());
    own telemetry: WrapperTelemetry? = null;
    own flush_executable: string? = null;
    own internal_helper = args == [FLUSH_TELEMETRY_COMMAND] || args.at(0) == "--replace";
    if (!internal_helper) {
        own directory = baml.sys.current_dir() catch (error) {
            _ => "",
        };
        telemetry = WrapperTelemetry.begin(args, directory);
    }
    defer {
        // A rejected drain must retain its queue for a later invocation, without
        // scheduling another helper that immediately retries the same rejection.
        if (!internal_helper) {
            WrapperTelemetry.finish(telemetry, executable = flush_executable);
        }
    }
    flush_executable = dispatch(telemetry) catch (error) {
        _ => {
            record_wrapper_error("dispatch", wrapper_error_category(error), "terminal");
            telemetry_event(telemetry, "wrapper_unhandled_error", fields = {
                "event_kind": "unhandled_error",
            });
            baml.io.eprintln(`error: ${error_message(error)}`);
            baml.sys.exit(if (error is root.clap.Error) {
                EXIT_USAGE
            } else {
                EXIT_FAILURE
            })
        },
    };
    baml.sys.exit(0);
}

// Self-update returns a copy safe for deferred telemetry delivery.
function dispatch(telemetry: WrapperTelemetry?) -> string? {
    own argv = baml.sys.argv();
    own forwarded = argv.slice(1, argv.length());
    if (forwarded == [FLUSH_TELEMETRY_COMMAND]) {
        TelemetryQueue.new().drain();
        return null;
    }
    if (forwarded.at(0) == "--replace") {
        WrapperUpdater.replace(forwarded.slice(1, forwarded.length()));
        return null;
    }
    own parsed = WrapperInvocation.parse(forwarded) catch (error) {
        _ => {
            record_wrapper_error("parse", wrapper_error_category(error), "propagated");
            throw error;
        },
    };
    own invocation = match (parsed) {
        own display: root.clap.Error => {
            baml.io.println(display.message);
            return null;
        },
        own invocation: WrapperInvocation => invocation,
    };
    invocation.telemetry = telemetry;
    own matches = invocation.matches;
    match (matches.sub) {
        null => {
            if (!matches.get_flag("version")) {
                baml.io.println(ROOT_HELP);
                return null;
            }
            invocation.print_version(forwarded.find((arg) -> bool { arg == "-V" }) ?? "--version");
            null
        },
        own sub: root.clap.SubCommand => {
            if (sub.matches.is_external()) {
                own names = sub.matches.external_args();
                if (sub.name != "help" || (names && !WRAPPER_COMMANDS.includes(names[0]))) {
                    return invocation.launch(forwarded);
                }
                baml.io.println(WrapperCli.help_for(names));
                return null;
            }
            if (sub.name == "self-update") {
                WrapperCli.output_format(sub.matches);
                return WrapperUpdater.update(telemetry = invocation.telemetry);
            }
            match (sub.matches.sub) {
                null => {
                    baml.io.println(WrapperCli.help_for([sub.name]));
                    null
                },
                own action: root.clap.SubCommand => {
                    WrapperCli.output_format(action.matches);
                    match (sub.name) {
                        "toolchain" => {
                            own command = management_command(
                                action.name,
                                action.matches,
                            ) catch (error) {
                                _ => {
                                    record_wrapper_error(
                                        "management_command",
                                        wrapper_error_category(error),
                                        "propagated",
                                    );
                                    throw error;
                                },
                            };
                            invocation.manage(command)
                        },
                        _ => WrapperUpdater.update(telemetry = invocation.telemetry),
                    }
                },
            }
        },
    }
}

// Keep the child result before sys.exit unwinds dispatch as cancellation. Standard
// streams still inherit; expose only status to the recording boundary.
function run_toolchain(binary: string, args: string[]) -> baml.sys.ProcessExit {
    own result = baml.sys.run(binary, args = args, env = {
        "BAML_CLI_ALLOW_DIRECT": "1",
    }) catch (error) {
        _ => {
            record_wrapper_error("child_launch", wrapper_error_category(error), "propagated");
            throw error;
        },
    };
    baml.sys.ProcessExit {
        exit_code: result.exit_code,
        signal: result.signal,
    }
}

function describe_selector(value: string) -> string {
    if (channel(value)) {
        own active = ChannelState.new().recorded(value) catch (error) {
            WrapperFailure => null,
        };
        if own active: string = active {
            return `${value} (${active})`;
        }
    }
    value
}

function previous_selector(original: string, global: bool) -> string {
    own doc = baml.toml.Table.parse(original);
    if (global) {
        if own defaults: baml.toml.Table = table_at(doc, "default", config_path()) {
            return describe_selector(string_at(defaults, "selector", config_path()) ?? "canary");
        }
        return describe_selector("canary");
    }
    if own toolchain: baml.toml.Table = table_at(doc, "toolchain", "baml.toml") {
        for (own key in ["version", "channel", "path"]) {
            if own value: string = string_at(toolchain, key, "baml.toml") {
                return describe_selector(value);
            }
        }
    }
    "not set"
}
