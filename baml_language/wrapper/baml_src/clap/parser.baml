class ValuesDone {}

class Opt {
    id: string,
}

class Pos {
    id: string,
}

type ParseState = ValuesDone | Opt | Pos;

class NoArg {}

class NoMatchingArg {
    arg: string,
}

class UnneededAttachedValue {
    rest: string,
    arg: Arg,
}

class MaybeHyphenValue {}

type ParseResult = ValuesDone
    | Opt
    | NoArg
    | NoMatchingArg
    | UnneededAttachedValue
    | MaybeHyphenValue;

class _Progress {
    mut state: ParseState,
    mut pos_counter: int,
    mut trailing_values: bool,
    mut deferred: string[],

    function start() -> _Progress {
        _Progress {
            state: ValuesDone {},
            pos_counter: 1,
            trailing_values: false,
            deferred: [],
        }
    }
}

class Parser {
    cmd: Command,

    function new(own cmd: Command) -> Parser {
        Parser { cmd: cmd }
    }

    function get_matches_with(self, mut matcher: ArgMatcher, raw: RawArgs, mut cursor: ArgCursor) -> null
        throws Error
    {
        self.parse(mut matcher, raw, mut cursor);
        self.resolve_pending(mut matcher);
        self.add_defaults(mut matcher);
        Validator.new(self.cmd.clone()).validate(matcher)
    }

    function parse(self, mut matcher: ArgMatcher, raw: RawArgs, mut cursor: ArgCursor) -> null
        throws Error
    {
        own progress = _Progress.start();
        own subcommand: Command? = null;
        while own arg_os: ParsedArg = raw.next(mut cursor) {
            if (!progress.trailing_values) {
                if (progress.state is ValuesDone) {
                    if own sub: Command = self.cmd.find_subcommand(arg_os.inner) {
                        if (sub._is_builtin_help(self.cmd)) {
                            self.parse_help_subcommand(raw.remaining(mut cursor));
                        }
                        subcommand = sub;
                        break;
                    }
                }
                if (self._read_flag(mut matcher, arg_os, raw, mut cursor, mut progress)) {
                    continue;
                }
            }
            if (self._read_positional(mut matcher, arg_os, raw, mut cursor, mut progress)) {
                return null;
            }
        }

        if borrow unknown: string = progress.deferred.at(0) {
            self._ignore_errors_of_pending(mut matcher);
            throw self.unknown_argument(unknown, [], matcher);
        }
        if own sub: Command = subcommand {
            self.parse_subcommand(own sub, mut matcher, raw, mut cursor);
        }
        null
    }

    function _read_flag(
        self,
        mut matcher: ArgMatcher,
        arg_os: ParsedArg,
        raw: RawArgs,
        mut cursor: ArgCursor,
        mut progress: _Progress,
    ) -> bool throws Error {
        if (arg_os.is_escape()) {
            if (!self._pending_allows_hyphen(progress.state)) {
                progress.trailing_values = true;
                return true;
            }
        } else {
            match (own self._parse_flag(mut matcher, arg_os, progress)) {
                own done: ValuesDone => {
                    progress.state = done;
                    return true;
                },
                own opt: Opt => {
                    progress.state = opt;
                    return true;
                },
                own unknown: NoMatchingArg => {
                    self._ignore_errors_of_pending(mut matcher);
                    if (!self.cmd.passes_externals_through) {
                        throw self.unknown_argument(unknown.arg, raw.remaining(mut cursor), matcher);
                    }
                    progress.deferred.push(unknown.arg);
                    return true;
                },
                own unneeded: UnneededAttachedValue => {
                    let used = self
                        ._given(matcher)
                        .filter((arg: Arg) -> bool { !arg.is_required })
                        .concat([unneeded.arg.clone()])
                        .map((arg: Arg) -> string { arg.id });
                    self._ignore_errors_of_pending(mut matcher);
                    throw Error.too_many_values(self.cmd, unneeded.arg, unneeded.rest, used);
                },
                NoArg | MaybeHyphenValue => {},
            }
        }
        let opt_id: string? = match (progress.state) {
            borrow opt: Opt => opt.id,
            _ => null,
        };
        if borrow id: string = opt_id {
            matcher.push_pending(id, null, arg_os.inner);
            progress.state = ValuesDone {};
            true
        } else {
            false
        }
    }

    function _parse_flag(
        self,
        mut matcher: ArgMatcher,
        arg_os: ParsedArg,
        progress: _Progress,
    ) -> ParseResult throws Error {
        match (own arg_os.to_long()) {
            own long: LongFlag => {
                self.parse_long_arg(mut matcher, long, progress.state, progress.pos_counter)
            },
            null => match (own arg_os.to_short()) {
                own shorts: ShortFlags => {
                    self.parse_short_arg(mut matcher, mut shorts, progress.state, progress.pos_counter)
                },
                null => NoArg {},
            },
        }
    }

    function _read_positional(
        self,
        mut matcher: ArgMatcher,
        arg_os: ParsedArg,
        raw: RawArgs,
        mut cursor: ArgCursor,
        mut progress: _Progress,
    ) -> bool throws Error {
        match (own self.cmd.positional_at(progress.pos_counter)) {
            own arg: Arg => {
                if (matcher.pending_id() != arg.id || !arg.is_multiple()) {
                    self.resolve_pending(mut matcher);
                }
                matcher.push_pending(arg.id, Identifier.Index, arg_os.inner);
                if (arg.is_multiple()) {
                    progress.state = Pos { id: arg.id };
                } else {
                    progress.pos_counter += 1;
                    progress.state = ValuesDone {};
                }
                false
            },
            null => {
                if (!self.cmd.externals_allowed) {
                    self._ignore_errors_of_pending(mut matcher);
                    throw self.match_arg_error(arg_os, progress.trailing_values);
                }
                self.resolve_pending(mut matcher);
                matcher.subcommand(self.external_subcommand(
                    arg_os.inner,
                    raw.remaining(mut cursor),
                    progress.trailing_values,
                ));
                true
            },
        }
    }

    function _given(self, matcher: ArgMatcher) -> Arg[] {
        matcher
            .explicit_ids()
            .filter_map((id: string) -> Arg? { self.cmd.find_arg(id) })
            .filter((arg: Arg) -> bool { !arg.is_hidden })
    }

    function _pending_allows_hyphen(self, state: ParseState) -> bool {
        let id = match (state) {
            borrow opt: Opt => opt.id,
            borrow pos: Pos => pos.id,
            ValuesDone => {
                return false;
            },
        };
        self.cmd.find_arg(id)?.hyphen_values_allowed ?? false
    }

    function _ignore_errors_of_pending(self, mut matcher: ArgMatcher) -> null {
        self.resolve_pending(mut matcher) catch (ignored) {
            Error => null,
        }
    }

    function parse_long_arg(
        self,
        mut matcher: ArgMatcher,
        long: LongFlag,
        state: ParseState,
        pos_counter: int,
    ) -> ParseResult throws Error {
        if (self._pending_allows_hyphen(state)) {
            return MaybeHyphenValue {};
        }
        match (own self.cmd.find_long(long.name)) {
            own arg: Arg => {
                if (arg.takes_value()) {
                    return self.parse_opt_value(Identifier.Long, long.value, arg, mut matcher);
                }
                match (long.value) {
                    borrow rest: string => UnneededAttachedValue {
                        rest: rest,
                        arg: arg,
                    },
                    null => self.react(Identifier.Long, ValueSource.CommandLine, arg, [], mut matcher),
                }
            },
            null => {
                if (self._positional_allows_hyphen(pos_counter)) {
                    MaybeHyphenValue {}
                } else {
                    NoMatchingArg {
                        arg: `--${long.name}`,
                    }
                }
            },
        }
    }

    function parse_short_arg(
        self,
        mut matcher: ArgMatcher,
        mut shorts: ShortFlags,
        state: ParseState,
        pos_counter: int,
    ) -> ParseResult throws Error {
        if (self._pending_allows_hyphen(state)) {
            return MaybeHyphenValue {};
        }
        if (
            self._positional_allows_hyphen(pos_counter)
                && shorts.chars.some((flag: string) -> bool { self.cmd.find_short(flag) == null })
        ) {
            return MaybeHyphenValue {};
        }
        own result: ParseResult = NoArg {};
        while own flag: string = shorts.next_flag() {
            match (own self.cmd.find_short(flag)) {
                null => {
                    return NoMatchingArg { arg: `-${flag}` };
                },
                own arg: Arg => {
                    if (arg.takes_value()) {
                        let attached = match (shorts.next_value()) {
                            borrow value: string if value.starts_with("=") => {
                                value.slice(1, value.length())
                            },
                            borrow value: string? => value,
                        };
                        return self.parse_opt_value(Identifier.Short, attached, arg, mut matcher);
                    }
                    result =
                        self.react(Identifier.Short, ValueSource.CommandLine, arg, [], mut matcher);
                },
            }
        }
        result
    }

    function _positional_allows_hyphen(self, pos_counter: int) -> bool {
        self.cmd.positional_at(pos_counter)?.hyphen_values_allowed ?? false
    }

    function parse_opt_value(
        self,
        ident: Identifier,
        attached: string?,
        arg: Arg,
        mut matcher: ArgMatcher,
    ) -> ParseResult throws Error {
        match (attached) {
            borrow value: string => self.react(ident, ValueSource.CommandLine, arg, [value], mut matcher),
            null => {
                self.resolve_pending(mut matcher);
                matcher.start_pending(arg.id, ident);
                Opt { id: arg.id }
            },
        }
    }

    function resolve_pending(self, mut matcher: ArgMatcher) -> null throws Error {
        if own pending: PendingArg = matcher.take_pending() {
            if borrow arg: Arg = self.cmd.find_arg(pending.id) {
                self.react(
                    pending.ident,
                    ValueSource.CommandLine,
                    arg,
                    pending.raw_vals,
                    mut matcher,
                );
            }
        }
        null
    }

    function react(
        self,
        ident: Identifier?,
        source: ValueSource,
        arg: Arg,
        raw_vals: string[],
        mut matcher: ArgMatcher,
    ) -> ParseResult throws Error {
        self.resolve_pending(mut matcher);
        if (source == ValueSource.CommandLine && arg.takes_value() && raw_vals.length() == 0) {
            throw Error.empty_value(self.cmd, arg);
        }
        match (arg.get_action()) {
            ArgAction.Set => {
                if (matcher.remove(arg.id)) {
                    throw Error.argument_repeated(self.cmd, arg);
                }
                self.push_arg_values(arg, raw_vals, source, mut matcher);
            },
            ArgAction.Append => {
                self.push_arg_values(arg, raw_vals, source, mut matcher);
            },
            ArgAction.SetTrue => {
                if (matcher.remove(arg.id)) {
                    throw Error.argument_repeated(self.cmd, arg);
                }
                let vals = if (raw_vals) { raw_vals.clone() } else { ["true"] };
                self.push_arg_values(arg, vals, source, mut matcher);
            },
            ArgAction.Help => throw self.help_err(),
            ArgAction.Version => {
                throw Error._display(
                    self.cmd,
                    ErrorKind.DisplayVersion,
                    self.cmd.render_version(),
                );
            },
        };
        ValuesDone {}
    }

    function push_arg_values(
        self,
        arg: Arg,
        raw_vals: string[],
        source: ValueSource,
        mut matcher: ArgMatcher,
    ) -> null throws Error {
        matcher.start_arg(arg.id, source);
        for (let value in raw_vals) {
            if (arg.possible && !arg.possible.includes(value)) {
                throw Error.invalid_value(self.cmd, arg, value);
            }
            matcher.add_val_to(arg.id, value);
        }
        null
    }

    function add_defaults(self, mut matcher: ArgMatcher) -> null throws Error {
        for (borrow arg in self.cmd.arg_list) {
            if (!matcher.contains(arg.id)) {
                let fallback = match (arg.get_action()) {
                    ArgAction.SetTrue => arg.default_text ?? "false",
                    _ => arg.default_text,
                };
                if borrow value: string = fallback {
                    self.react(null, ValueSource.DefaultValue, arg, [value], mut matcher);
                }
            }
        }
        null
    }

    function parse_help_subcommand(self, names: string[]) -> never throws Error {
        own target = self.cmd.clone();
        for (let name in names) {
            target =
                target.find_subcommand(name) ?? throw Error.unrecognized_subcommand(target, name);
        }
        throw Parser.new(own target).help_err();
    }

    function help_err(self) -> Error {
        Error._display(self.cmd, ErrorKind.DisplayHelp, Help.of(self.cmd))
    }

    function parse_subcommand(
        self,
        own sub: Command,
        mut matcher: ArgMatcher,
        raw: RawArgs,
        mut cursor: ArgCursor,
    ) -> null throws Error {
        own sub_matcher = ArgMatcher.new();
        let sub_name = sub.name;
        Parser.new(own sub).get_matches_with(mut sub_matcher, raw, mut cursor);
        matcher.subcommand(SubCommand {
            name: sub_name,
            matches: sub_matcher.into_matches(),
        })
    }

    function external_subcommand(self, name: string, args: string[], escaped: bool) -> SubCommand
        throws Error
    {
        own sub_matcher = ArgMatcher.new();
        sub_matcher.start_arg(EXTERNAL_ID, ValueSource.CommandLine);
        for (let arg in args) {
            sub_matcher.add_val_to(EXTERNAL_ID, arg);
        }
        if (self.cmd.passes_externals_through && !escaped) {
            self._read_globals(mut sub_matcher, RawArgs.new(args.clone())) catch (error) {
                Error => throw Error {
                    kind: error.kind,
                    message: error.message,
                    command_path: self.cmd.path.concat([name]),
                },
            };
        }
        SubCommand {
            name: name,
            matches: sub_matcher.into_matches(),
        }
    }

    // The arguments may span several of the external program's command
    // levels, so a global given again is a deeper one: the last wins, and
    // a repeat at one level is the external program's to reject.
    function _read_globals(self, mut matcher: ArgMatcher, raw: RawArgs) -> null throws Error {
        own cursor = raw.cursor();
        own order: string[] = [];
        own hits: map<string, _GlobalHit> = {};
        own given: map<string, string[]> = {};
        while own arg_os: ParsedArg = raw.next(mut cursor) {
            if (arg_os.is_escape()) {
                break;
            }
            own found = match (own arg_os.to_long()) {
                own long: LongFlag => _GlobalHit.of(self.cmd.find_long(long.name), long.value),
                null => match (own arg_os.to_short()) {
                    null => null,
                    own shorts: ShortFlags => {
                        own arg = self.cmd.find_short(shorts.next_flag() ?? "");
                        let attached = match (shorts.next_value()) {
                            borrow value: string if value.starts_with("=") => {
                                value.slice(1, value.length())
                            },
                            borrow value: string? => value,
                        };
                        _GlobalHit.of(own arg, attached)
                    },
                },
            };
            if own hit: _GlobalHit = found {
                own vals = if (!hit.arg.takes_value()) {
                    []
                } else {
                    [hit.attached ?? self._next_value(hit.arg, raw, mut cursor)]
                };
                let hit_id = hit.arg.id;
                if (!hits.has(hit_id)) {
                    order.push(hit_id);
                }
                hits.set(hit_id, own hit);
                given.set(hit_id, own vals);
            }
        }
        for (let id in order) {
            self.react(
                null,
                ValueSource.CommandLine,
                hits[id].arg,
                given[id],
                mut matcher,
            );
        }
        null
    }

    function _next_value(self, arg: Arg, raw: RawArgs, mut cursor: ArgCursor) -> string throws Error {
        match (own raw.peek(cursor)) {
            own next: ParsedArg if arg.hyphen_values_allowed || next.is_value() => {
                raw.next(mut cursor);
                next.inner
            },
            _ => throw Error.empty_value(self.cmd, arg),
        }
    }

    function unknown_argument(
        self,
        arg: string,
        remaining: string[],
        matcher: ArgMatcher,
    ) -> Error {
        if (!arg.starts_with("--")) {
            return Error.unknown_argument(
                self.cmd,
                arg,
                self._as_value_tip(arg),
                Usage.of(self.cmd),
            );
        }
        let name = arg.slice(2, arg.length());
        let similar = self.cmd.find_long(
            Suggestions.did_you_mean(name, Parser._longs(self.cmd)).at(-1) ?? "",
        );
        let used = self
            ._given(matcher)
            .map((arg: Arg) -> string { arg.id })
            .concat(match (similar) {
                borrow arg: Arg => [arg.id],
                null => [],
            });
        let tips: string[] = match (self._similar_flag_tip(similar, name, remaining)) {
            borrow tip: string => [tip],
            null => self._as_value_tip(arg),
        };
        Error.unknown_argument(
            self.cmd,
            arg,
            tips,
            Usage.with(self.cmd, used, Usage.required_ids(self.cmd)),
        )
    }

    function _as_value_tip(self, arg: string) -> string[] {
        if (self.cmd.positionals().length() > 0) {
            [`to pass '${arg}' as a value, use '-- ${arg}'`]
        } else {
            []
        }
    }

    function _similar_flag_tip(self, similar: Arg?, name: string, remaining: string[]) -> string? {
        if borrow arg: Arg = similar {
            return `a similar argument exists: '--${arg.long_name ?? ""}'`;
        }
        own nearest: _SubcommandFlag? = null;
        for (borrow sub in self.cmd.subcommand_list) {
            if borrow position: int = remaining.index_of(sub.name) {
                if borrow flag: string = Suggestions.did_you_mean(name, Parser._longs(sub)).at(-1) {
                    let closer = match (nearest) {
                        null => true,
                        borrow current: _SubcommandFlag => position < current.position,
                    };
                    if (closer) {
                        nearest = _SubcommandFlag {
                            subcommand: sub.name,
                            flag: flag,
                            position: position,
                        };
                    }
                }
            }
        }
        match (nearest) {
            null => null,
            borrow found: _SubcommandFlag => `'${found.subcommand} --${found.flag}' exists`,
        }
    }

    function _longs(cmd: Command) -> string[] {
        cmd.arg_list.filter_map((arg: Arg) -> string? { arg.long_name })
    }

    function match_arg_error(self, arg_os: ParsedArg, trailing_values: bool) -> Error {
        if (trailing_values && self.cmd.find_subcommand(arg_os.inner) != null) {
            return Error.unknown_argument(
                self.cmd,
                arg_os.inner,
                [
                    `subcommand '${arg_os.inner}' exists; to use it, remove the '--' before it`,
                ],
                Usage.of(self.cmd),
            );
        }
        if (self.cmd.has_subcommands()) {
            let similar = Suggestions.did_you_mean(
                arg_os.inner,
                self.cmd.subcommand_list.map((sub: Command) -> string { sub.name }),
            );
            if (similar) {
                return Error.invalid_subcommand(self.cmd, arg_os.inner, similar);
            }
            if (self.cmd.positionals().length() == 0) {
                return Error.unrecognized_subcommand(self.cmd, arg_os.inner);
            }
        }
        Error.unknown_argument(self.cmd, arg_os.inner, [], Usage.of(self.cmd))
    }
}

class _GlobalHit {
    arg: Arg,
    attached: string?,

    function of(own found: Arg?, attached: string?) -> _GlobalHit? {
        match (own found) {
            own arg: Arg if arg.is_global => _GlobalHit {
                arg: arg,
                attached: attached,
            },
            _ => null,
        }
    }
}

class _SubcommandFlag {
    subcommand: string,
    flag: string,
    position: int,
}
