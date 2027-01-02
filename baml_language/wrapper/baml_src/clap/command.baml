class Command {
    name: string,
    mut about_text: string?,
    mut version_text: string?,
    mut arg_list: Arg[],
    mut subcommand_list: Command[],
    mut is_subcommand_required: bool,
    mut externals_allowed: bool,
    mut passes_externals_through: bool,
    mut help_flag_disabled: bool,
    mut version_flag_disabled: bool,
    mut help_subcommand_disabled: bool,
    mut is_hidden: bool,
    mut help_override: string?,
    mut after_help_text: string?,
    mut path: string[],
    mut root_name: string,
    mut usage_name: string,
    mut is_built: bool,

    implements baml.Clone {}

    function new(name: string) -> Command {
        Command {
            name: name,
            about_text: null,
            version_text: null,
            arg_list: [],
            subcommand_list: [],
            is_subcommand_required: false,
            externals_allowed: false,
            passes_externals_through: false,
            help_flag_disabled: false,
            version_flag_disabled: false,
            help_subcommand_disabled: false,
            is_hidden: false,
            help_override: null,
            after_help_text: null,
            path: [],
            root_name: name,
            usage_name: name,
            is_built: false,
        }
    }

    function about(own self, text: string) -> Command {
        self.about_text = text;
        self
    }

    function version(own self, text: string) -> Command {
        self.version_text = text;
        self
    }

    function arg(own self, own arg: Arg) -> Command {
        self.arg_list.push(own arg);
        self
    }

    function subcommand(own self, own sub: Command) -> Command {
        self.subcommand_list.push(own sub);
        self
    }

    function subcommand_required(own self, yes: bool) -> Command {
        self.is_subcommand_required = yes;
        self
    }

    function allow_external_subcommands(own self, yes: bool) -> Command {
        self.externals_allowed = yes;
        self
    }

    // Beyond clap, for a launcher that hands external subcommands to
    // another program with its own options. Implies
    // `allow_external_subcommands`, and:
    // - options this command does not declare are accepted in front of
    //   an external subcommand, because they are that program's;
    // - global args are also read out of the external subcommand's
    //   arguments, up to any `--`, as if it were one level deeper; one
    //   given again there is deeper still, so the last wins.
    function external_subcommand_passthrough(own self, yes: bool) -> Command {
        self.passes_externals_through = yes;
        self.externals_allowed = self.externals_allowed || yes;
        self
    }

    function disable_help_flag(own self, yes: bool) -> Command {
        self.help_flag_disabled = yes;
        self
    }

    function disable_version_flag(own self, yes: bool) -> Command {
        self.version_flag_disabled = yes;
        self
    }

    function disable_help_subcommand(own self, yes: bool) -> Command {
        self.help_subcommand_disabled = yes;
        self
    }

    function hide(own self, yes: bool) -> Command {
        self.is_hidden = yes;
        self
    }

    function override_help(own self, text: string) -> Command {
        self.help_override = text;
        self
    }

    function after_help(own self, text: string) -> Command {
        self.after_help_text = text;
        self
    }

    function try_get_matches_from(mut self, args: string[]) -> ArgMatches throws Error {
        self.build();
        let raw = RawArgs.new(args.clone());
        own matcher = ArgMatcher.new();
        own cursor = raw.cursor();
        Parser.new(self.clone()).get_matches_with(mut matcher, raw, mut cursor);
        matcher.propagate_globals(self._used_global_ids(matcher.matches));
        matcher.into_matches()
    }

    function try_get_matches(mut self) -> ArgMatches throws Error {
        let argv = baml.sys.argv();
        self.try_get_matches_from(argv.slice(1, argv.length()))
    }

    function build(mut self) -> null {
        self._build([], self.name, self.name, [])
    }

    function _build(
        mut self,
        own path: string[],
        root_name: string,
        usage_name: string,
        inherited: Arg[],
    ) -> null {
        if (self.is_built) {
            return null;
        }
        self.is_built = true;
        self.path = path;
        self.root_name = root_name;
        self.usage_name = usage_name;
        self._number_args();
        self._inherit(inherited);
        self._add_builtin_args();
        self._add_help_subcommand();
        let globals = self.arg_list.filter((arg: Arg) -> bool { arg.is_global });
        own i = 0;
        while (i < self.subcommand_list.length()) {
            let sub_name = self.subcommand_list[i].name;
            let is_help = self.subcommand_list[i]._is_builtin_help(self);
            let sub_usage = self._usage_name_of(self.subcommand_list[i]);
            let sub_path = self.path.concat([sub_name]);
            let passed: Arg[] = if (is_help) {
                []
            } else {
                globals.clone()
            };
            self.subcommand_list[i]._build(
                own sub_path,
                root_name,
                sub_usage,
                passed,
            );
            i += 1;
        }
        null
    }

    function _usage_name_of(self, sub: Command) -> string {
        [self.usage_name]
            .concat(Usage.required(self))
            .concat([sub.name])
            .join(" ")
    }

    function _number_args(mut self) -> null {
        own positional_index = 1;
        own display_order = 0;
        own i = 0;
        while (i < self.arg_list.length()) {
            if (self.arg_list[i].is_positional()) {
                self.arg_list[i].index = positional_index;
                positional_index += 1;
            } else {
                self.arg_list[i].display_order = display_order;
                display_order += 1;
            }
            i += 1;
        }
        null
    }

    function _add_builtin_args(mut self) -> null {
        if (!self.help_flag_disabled && self.find_arg("help") == null) {
            own help = Arg.new("help")
                .short("h")
                .long("help")
                .action(ArgAction.Help)
                .help("Print help");
            help.display_order = HELP_DISPLAY_ORDER;
            self.arg_list.push(own help);
        }
        if (
            !self.version_flag_disabled
                && self.version_text != null
                && self.find_arg("version") == null
        ) {
            own version = Arg.new("version")
                .short("V")
                .long("version")
                .action(ArgAction.Version)
                .help("Print version");
            version.display_order = VERSION_DISPLAY_ORDER;
            self.arg_list.push(own version);
        }
        null
    }

    function _add_help_subcommand(mut self) -> null {
        if (self.has_builtin_help_subcommand() && self.find_subcommand("help") == null) {
            self.subcommand_list.push(
                Command.new("help")
                    .about("Print this message or the help of the given subcommand(s)")
                    .disable_help_flag(true)
                    .arg(
                        Arg.new("command")
                            .value_name("COMMAND")
                            .action(ArgAction.Append)
                            .help("Print help for the subcommand(s)"),
                    ),
            );
        }
        null
    }

    function _inherit(mut self, globals: Arg[]) -> null {
        for (borrow global in globals) {
            if (self.find_arg(global.id) == null) {
                self.arg_list.push(global.clone());
            }
        }
        null
    }

    function _is_builtin_help(self, parent: Command) -> bool {
        self.name == "help" && parent.has_builtin_help_subcommand()
    }

    function has_builtin_help_subcommand(self) -> bool {
        !self.help_subcommand_disabled && self.has_subcommands()
    }

    function _used_global_ids(self, matches: ArgMatches) -> string[] {
        let own_ids = self.arg_list
            .filter((arg: Arg) -> bool {
                arg.is_global && matches.contains_id(arg.id)
            })
            .map((arg: Arg) -> string { arg.id });
        let below: string[] = match (matches.sub) {
            null => [],
            borrow sub: SubCommand => match (own self.find_subcommand(sub.name)) {
                null => self._used_global_ids(sub.matches),
                own cmd: Command => cmd._used_global_ids(sub.matches),
            },
        };
        own_ids.concat(below.filter((id: string) -> bool { !own_ids.includes(id) }))
    }

    function find_arg(self, id: string) -> Arg? {
        self.arg_list.find((arg: Arg) -> bool { arg.id == id })?.clone()
    }

    function find_long(self, name: string) -> Arg? {
        self.arg_list.find((arg: Arg) -> bool { arg.long_name == name })?.clone()
    }

    function find_short(self, name: string) -> Arg? {
        self.arg_list.find((arg: Arg) -> bool { arg.short_name == name })?.clone()
    }

    function find_subcommand(self, name: string) -> Command? {
        self.subcommand_list.find((sub: Command) -> bool { sub.name == name })?.clone()
    }

    function positionals(self) -> Arg[] {
        self.arg_list.filter((arg: Arg) -> bool { arg.is_positional() })
    }

    function positional_at(self, index: int) -> Arg? {
        self.arg_list.find((arg: Arg) -> bool { arg.index == index })?.clone()
    }

    function options(self) -> Arg[] {
        self.arg_list.filter((arg: Arg) -> bool { !arg.is_positional() })
    }

    function has_subcommands(self) -> bool {
        self.subcommand_list.length() > 0
    }

    function has_visible_subcommands(self) -> bool {
        self.subcommand_list.some((sub: Command) -> bool { !sub.is_hidden })
    }

    function get_bin_name(self) -> string {
        [self.root_name].concat(self.path).join(" ")
    }

    function render_usage(mut self) -> string {
        self.build();
        `Usage: ${Usage.of(self)}`
    }

    function render_help(mut self) -> string {
        self.build();
        Help.of(self)
    }

    function render_version(self) -> string {
        `${self.name} ${self.version_text ?? ""}`.trim_end()
    }
}
