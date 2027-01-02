enum Identifier {
    Short,
    Long,
    Index,
}

class PendingArg {
    id: string,
    ident: Identifier?,
    mut raw_vals: string[],

    implements baml.Clone {}
}

class ArgMatcher {
    mut matches: ArgMatches,
    mut pending: PendingArg?,

    function new() -> ArgMatcher {
        ArgMatcher {
            matches: ArgMatches.new(),
            pending: null,
        }
    }

    function contains(self, id: string) -> bool {
        self.matches.contains_id(id)
    }

    function check_explicit(self, id: string) -> bool {
        self.matches.value_source(id) == ValueSource.CommandLine
    }

    function explicit_ids(self) -> string[] {
        own out: string[] = [];
        for (let id in self.matches.args.keys()) {
            if (self.check_explicit(id)) {
                out.push(id);
            }
        }
        out
    }

    function remove(mut self, id: string) -> bool {
        let explicit = self.check_explicit(id);
        self.matches.args.delete(id);
        explicit
    }

    function start_arg(mut self, id: string, source: ValueSource) -> null {
        if (self.matches.args.has(id)) {
            self.matches.args[id].source = source;
        } else {
            self.matches.args.set(id, MatchedArg {
                source: source,
                vals: [],
            });
        }
        null
    }

    function add_val_to(mut self, id: string, value: string) -> null {
        self.matches.args[id].vals.push(value);
        null
    }

    function start_pending(mut self, id: string, ident: Identifier?) -> null {
        let same = match (self.pending) {
            borrow pending: PendingArg if pending.id == id => true,
            _ => false,
        };
        if (!same) {
            self.pending = PendingArg {
                id: id,
                ident: ident,
                raw_vals: [],
            };
        }
        null
    }

    function push_pending(mut self, id: string, ident: Identifier?, value: string) -> null {
        self.start_pending(id, ident);
        if borrow mut pending: PendingArg = self.pending {
            pending.raw_vals.push(value);
        }
        null
    }

    function pending_id(self) -> string? {
        self.pending?.id
    }

    function take_pending(mut self) -> PendingArg? {
        own pending = self.pending?.clone();
        self.pending = null;
        pending
    }

    function subcommand(mut self, own sub: SubCommand) -> null {
        self.matches.sub = sub;
        null
    }

    function into_matches(own self) -> ArgMatches {
        own ArgMatcher { matches, pending: _ } = self;
        matches
    }

    // Gives every level the same value for each global arg: the one
    // from the deepest level that has it, unless a shallower level's
    // came from a stronger source.
    function propagate_globals(mut self, global_ids: string[]) -> null {
        own vals: map<string, MatchedArg> = {};
        ArgMatcher._fill_in_global_values(mut self.matches, global_ids, mut vals)
    }

    function _fill_in_global_values(
        mut matches: ArgMatches,
        global_ids: string[],
        mut vals: map<string, MatchedArg>,
    ) -> null {
        for (let id in global_ids) {
            if borrow matched: MatchedArg = matches.args.get(id) {
                own keep = match (vals.get(id)) {
                    borrow parent: MatchedArg if ArgMatcher._outranks(parent.source, matched.source) =>
                        { parent.clone() },
                    _ => matched.clone(),
                };
                vals.set(id, own keep);
            }
        }
        if borrow mut sub: SubCommand = matches.sub {
            ArgMatcher._fill_in_global_values(mut sub.matches, global_ids, mut vals);
        }
        for (let id in vals.keys()) {
            matches.args.set(id, vals[id].clone());
        }
        null
    }

    function _outranks(left: ValueSource, right: ValueSource) -> bool {
        left == ValueSource.CommandLine && right == ValueSource.DefaultValue
    }
}
