class ProjectConfiguration {
    path: string,
    text: string,

    function new(path: string, text: string) -> Self {
        own config = ProjectConfiguration {
            path: path,
            text: text,
        };
        config.validate();
        config
    }

    function validate(self) -> null {
        own doc = parse_document(self.path, self.text);
        baml.json.to<ProjectShape>(doc.to_json(), naming = baml.json.Naming.Aliased) catch (error) {
            baml.json.DecodeError => fail(`${self.path}: ${error.message}`),
        };
        // JSON renders TOML datetimes as strings. Check string-valued fields in
        // the original tree too, so a date cannot masquerade as a valid setting.
        if own boundary: baml.toml.Table = table_at(doc, "boundary", self.path) {
            validate_strings(boundary, ["project", "api_url"], self.path);
        }
        if own telemetry: baml.toml.Table = table_at(doc, "telemetry", self.path) {
            for (own section in ["build", "bridge"]) {
                if own producer: baml.toml.Table = table_at(telemetry, section, self.path) {
                    validate_strings(
                        producer,
                        [
                            "embed_telemetry_api_key_from_env_var",
                            "embed_telemetry_env",
                        ],
                        self.path,
                    );
                }
            }
        }
        if own dependencies: baml.toml.Table = table_at(doc, "dependencies", self.path) {
            for (own key in dependencies.items.keys()) {
                if own dependency: baml.toml.Table = table_at(dependencies, key, self.path) {
                    validate_strings(dependency, ["path"], self.path);
                }
            }
        }
        if own bridges: baml.toml.Table = table_at(doc, "bridge", self.path) {
            for (own key in bridges.items.keys()) {
                if own bridge_options: baml.toml.Table = table_at(bridges, key, self.path) {
                    validate_strings(
                        bridge_options,
                        [
                            "language",
                            "recipe",
                            "naming_convention",
                            "client_mode",
                            "destination",
                            "sdk_import_path",
                            "package_name",
                        ],
                        self.path,
                    );
                }
            }
        }
        if own scripts: baml.toml.Table = table_at(doc, "scripts", self.path) {
            for (own key in scripts.items.keys()) {
                match (scripts.items[key]) {
                    string => {},
                    own tokens: baml.toml.Item[] => {
                        validate_string_items(tokens, self.path);
                    },
                    _ => {
                        ensure(
                            false,
                            `${self.path}: scripts.${key} must be a string or string array`,
                        );
                    },
                }
            }
        }
        if own test_options: baml.toml.Table = table_at(doc, "test", self.path) {
            validate_strings(test_options, ["default"], self.path);
            if own profiles: baml.toml.Table = table_at(test_options, "profiles", self.path) {
                for (own key in profiles.items.keys()) {
                    if own profile: baml.toml.Table = table_at(profiles, key, self.path) {
                        match (profile.items.get("args")) {
                            null => {},
                            own tokens: baml.toml.Item[] => {
                                validate_string_items(tokens, self.path);
                            },
                            _ => {
                                ensure(
                                    false,
                                    `${self.path}: test profile args must be a string array`,
                                );
                            },
                        }
                    }
                }
            }
        }
        if own package: baml.toml.Table = table_at(doc, "package", self.path) {
            string_at(package, "name", self.path);
            match (package.items.get("prelude")) {
                null | bool => {},
                _ => {
                    ensure(false, `${self.path}: package.prelude must be a boolean`);
                },
            }
        }
        if own toolchain: baml.toml.Table = table_at(doc, "toolchain", self.path) {
            for (own key in ["version", "channel", "path"]) {
                if own value: string = string_at(toolchain, key, self.path) {
                    if (key == "version") {
                        version(value);
                    }
                    if (key == "channel") {
                        ensure(channel(value), `${self.path}: invalid toolchain.channel`);
                    }
                    if (key == "path") {
                        ensure(value.trim() != "", `${self.path}: empty toolchain.path`);
                    }
                }
            }
        }
        null
    }
}

class UserConfiguration {
    text: string,

    function new(text: string) -> Self {
        own config = UserConfiguration { text: text };
        config.validate();
        config
    }

    function validate(self) -> null {
        own doc = parse_document(config_path(), self.text);
        if own defaults: baml.toml.Table = table_at(doc, "default", config_path()) {
            if own value: string = string_at(defaults, "selector", config_path()) {
                validate_selector(value);
            }
        }
        if own update: baml.toml.Table = table_at(doc, "update", config_path()) {
            match (update.items.get("auto_check")) {
                null | bool => {},
                _ => {
                    ensure(
                        false,
                        `${config_path()}: update.auto_check must be a boolean`,
                    );
                },
            }
        }
        null
    }
}

class ChannelState {
    path: string,

    function new() -> Self {
        ChannelState { path: state_path() }
    }

    function validate(self) -> null {
        self.validate_text(read_text(self.path))
    }

    function validate_text(self, text: string) -> null {
        own doc = parse_document(self.path, text);
        if own channels: baml.toml.Table = table_at(doc, "channels", self.path) {
            for (own key in channels.items.keys()) {
                own value = table_at(channels, key, self.path);
                if own value: baml.toml.Table = value {
                    validate_channel(value, `${self.path}: channels.${key}`);
                }
            }
        }
        null
    }

    function recorded(self, name: string) -> string? {
        own doc = document(self.path);
        if own channels: baml.toml.Table = table_at(doc, "channels", self.path) {
            if own entry: baml.toml.Table = table_at(channels, name, self.path) {
                own base = string_at(entry, "manifest_base_url", self.path);
                ensure(
                    base == null || base == ReleaseStore.new().base,
                    `${self.path}: channel ${name} was selected from a different manifest source`,
                );
                own active = string_at(entry, "active_version", self.path)
                    ?? throw MissingConfigurationField {
                        path: self.path,
                        fields: ["channels", name, "active_version"],
                    };
                version(active);
                return active;
            }
        }
        null
    }

    function source_matches(self, name: string) -> bool {
        own doc = document(self.path);
        if own channels: baml.toml.Table = table_at(doc, "channels", self.path) {
            if own entry: baml.toml.Table = table_at(channels, name, self.path) {
                own base = string_at(entry, "manifest_base_url", self.path);
                return base == null || base == ReleaseStore.new().base;
            }
        }
        false
    }
}
