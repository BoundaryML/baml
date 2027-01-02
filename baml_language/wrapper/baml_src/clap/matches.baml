enum ValueSource {
    DefaultValue,
    CommandLine,
}

class MatchedArg {
    mut source: ValueSource,
    mut vals: string[],

    implements baml.Clone {}
}

class SubCommand {
    name: string,
    mut matches: ArgMatches,

    implements baml.Clone {}
}

const EXTERNAL_ID = "";

class ArgMatches {
    mut args: map<string, MatchedArg>,
    mut sub: SubCommand?,

    implements baml.Clone {}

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
        self.args.get(id)?.vals.clone() ?? []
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
        self.sub?.clone()
    }

    function subcommand_name(self) -> string? {
        self.sub?.name
    }

    function subcommand_matches(self, name: string) -> ArgMatches? {
        match (self.sub) {
            borrow sub: SubCommand if sub.name == name => sub.matches.clone(),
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
            borrow sub: SubCommand => [sub.name].concat(sub.matches.subcommand_path()),
        }
    }
}
