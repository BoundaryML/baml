enum ValueSource {
    DefaultValue,
    CommandLine,
}

class MatchedArg {
    source: ValueSource,
    vals: string[],
}

class SubCommand {
    name: string,
    matches: ArgMatches,
}

global EXTERNAL_ID = "";

class ArgMatches {
    args: map<string, MatchedArg>,
    sub: SubCommand?,

    function new() -> ArgMatches {
        ArgMatches {
            args: {},
            sub: null,
        }
    }

    function get_one(self, id: string) -> string? {
        self.get_many(id).at(0)
    }

    function get_many(self, id: string) -> string[] {
        self.args.get(id)?.vals ?? []
    }

    function get_flag(self, id: string) -> bool {
        self.get_one(id) == "true"
    }

    function contains_id(self, id: string) -> bool {
        self.args.get(id) != null
    }

    function value_source(self, id: string) -> ValueSource? {
        self.args.get(id)?.source
    }

    function subcommand(self) -> SubCommand? {
        self.sub
    }

    function subcommand_name(self) -> string? {
        self.sub?.name
    }

    function subcommand_matches(self, name: string) -> ArgMatches? {
        match (self.sub) {
            own sub: SubCommand if sub.name == name => sub.matches,
            _ => null,
        }
    }

    function is_external(self) -> bool {
        self.contains_id(EXTERNAL_ID)
    }

    function external_args(self) -> string[] {
        self.get_many(EXTERNAL_ID)
    }

    function subcommand_path(self) -> string[] {
        match (self.sub) {
            null => [],
            own sub: SubCommand => [sub.name].concat(sub.matches.subcommand_path()),
        }
    }
}
