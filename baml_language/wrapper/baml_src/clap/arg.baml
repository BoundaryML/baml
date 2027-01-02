enum ArgAction {
    Set,
    Append,
    SetTrue,
    Help,
    Version,
}

const HELP_DISPLAY_ORDER = 1000000;

const VERSION_DISPLAY_ORDER = 1000001;

class Arg {
    id: string,
    mut long_name: string?,
    mut short_name: string?,
    mut arg_action: ArgAction?,
    mut value_label: string?,
    mut help_text: string?,
    mut is_required: bool,
    mut is_global: bool,
    mut is_hidden: bool,
    mut default_text: string?,
    mut possible: string[],
    mut conflict_ids: string[],
    mut require_ids: string[],
    mut hyphen_values_allowed: bool,
    mut index: int?,
    mut display_order: int,

    implements baml.Clone {}

    function new(id: string) -> Arg {
        Arg {
            id: id,
            long_name: null,
            short_name: null,
            arg_action: null,
            value_label: null,
            help_text: null,
            is_required: false,
            is_global: false,
            is_hidden: false,
            default_text: null,
            possible: [],
            conflict_ids: [],
            require_ids: [],
            hyphen_values_allowed: false,
            index: null,
            display_order: 0,
        }
    }

    function long(own self, name: string) -> Arg {
        self.long_name = name;
        self
    }

    function short(own self, name: string) -> Arg {
        self.short_name = name;
        self
    }

    function action(own self, action: ArgAction) -> Arg {
        self.arg_action = action;
        self
    }

    function value_name(own self, name: string) -> Arg {
        self.value_label = name;
        self
    }

    function help(own self, text: string) -> Arg {
        self.help_text = text;
        self
    }

    function required(own self, yes: bool) -> Arg {
        self.is_required = yes;
        self
    }

    function global(own self, yes: bool) -> Arg {
        self.is_global = yes;
        self
    }

    function hide(own self, yes: bool) -> Arg {
        self.is_hidden = yes;
        self
    }

    function default_value(own self, value: string) -> Arg {
        self.default_text = value;
        self
    }

    function value_parser(own self, own values: string[]) -> Arg {
        self.possible = values;
        self
    }

    function conflicts_with(own self, id: string) -> Arg {
        self.conflict_ids.push(id);
        self
    }

    function requires(own self, id: string) -> Arg {
        self.require_ids.push(id);
        self
    }

    function allow_hyphen_values(own self, yes: bool) -> Arg {
        self.hyphen_values_allowed = yes;
        self
    }

    function is_positional(self) -> bool {
        self.long_name == null && self.short_name == null
    }

    function get_action(self) -> ArgAction {
        self.arg_action ?? ArgAction.Set
    }

    function takes_value(self) -> bool {
        match (self.get_action()) {
            ArgAction.Set | ArgAction.Append => true,
            ArgAction.SetTrue | ArgAction.Help | ArgAction.Version => false,
        }
    }

    function is_builtin(self) -> bool {
        match (self.get_action()) {
            ArgAction.Help | ArgAction.Version => true,
            ArgAction.Set | ArgAction.Append | ArgAction.SetTrue => false,
        }
    }

    function is_multiple(self) -> bool {
        self.get_action() == ArgAction.Append
    }

    function get_value_name(self) -> string {
        self.value_label ?? self.id
    }

    function sort_key(self) -> string {
        let key = match (self.short_name) {
            borrow short: string => {
                let rank = if (short == short.to_lower_case()) {
                    "0"
                } else {
                    "1"
                };
                `${short.to_lower_case()}${rank}`
            },
            null => self.long_name ?? `{${self.id}`,
        };
        `${Arg._padded(self.display_order)}${key}`
    }

    function _padded(order: int) -> string {
        let digits = order.to_string();
        `${"0".repeat(8 - digits.length())}${digits}`
    }

    function help_spec(self) -> string {
        if (self.is_positional()) {
            return self.to_string();
        }
        let short = match (self.short_name) {
            borrow short: string => `-${short}`,
            null => "  ",
        };
        let separator = if (self.short_name != null && self.long_name != null) {
            ", "
        } else {
            "  "
        };
        let long = match (self.long_name) {
            borrow long: string => `--${long}`,
            null => "",
        };
        let value = if (self.takes_value()) {
            ` <${self.get_value_name()}>`
        } else {
            ""
        };
        `${short}${separator}${long}${value}`.trim_end()
    }

    function help_annotated(self) -> string {
        let notes = [
            self.help_text,
            match (self.default_text) {
                null => null,
                borrow value: string => `[default: ${value}]`,
            },
            if (self.possible) {
                `[possible values: ${self.possible.join(", ")}]`
            } else {
                null
            },
        ];
        notes
            .filter_map((note: string?) -> string? { note })
            .join(" ")
    }

    function positional_usage(self, required: bool) -> string {
        let many = if (self.is_multiple()) { "..." } else { "" };
        if (required) {
            `<${self.get_value_name()}>${many}`
        } else {
            `[${self.get_value_name()}]${many}`
        }
    }

    implements baml.ToString {
        function to_string(self) -> string {
            if (self.is_positional()) {
                return self.positional_usage(self.is_required);
            }
            let name = match (self.long_name) {
                borrow long: string => `--${long}`,
                null => `-${self.short_name ?? ""}`,
            };
            if (self.takes_value()) {
                `${name} <${self.get_value_name()}>`
            } else {
                name
            }
        }
    }
}
