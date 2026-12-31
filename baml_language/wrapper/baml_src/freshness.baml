function passive_refresh(name: string, refresh: () -> null) -> null {
    own config = document(config_path());
    if own update: baml.toml.Table = table_at(config, "update", config_path()) {
        match (update.items.get("auto_check")) {
            null | true => {},
            _ => {
                return null;
            },
        }
    }
    own cache = ReleaseStore.new().cache;
    baml.fs.mkdir(cache, baml.fs.MkdirOptions { recursive: true });
    own marker = `${cache}/${name}.last-check`;
    own lock = try_lock(`${marker}.lock`) ?? return null;
    defer {
        lock.close();
    }
    own checked = if (baml.fs.exists(marker)) {
        bigint.parse(baml.fs.read(marker)) catch (error) {
            baml.errors.ParseError => null,
        }
    } else {
        null
    };
    if own checked: bigint = checked {
        if (
            baml.time.Instant.from_timestamp_milliseconds(checked)
                .elapsed()
                .to_milliseconds()
                < CHANNEL_REFRESH_INTERVAL.to_milliseconds()
        ) {
            return null;
        }
    }
    // Failed attempts count too, so offline users do not pay a timeout on every launch.
    baml.fs.write(
        marker,
        baml.time.Instant.now()
            .to_timestamp_milliseconds()
            .to_string(),
    );
    refresh()
}

class WrapperFreshness {
    function warn_if_outdated() -> bool {
        WrapperFreshness.warn_impl() catch (error) {
            WrapperFailure => {
                record_wrapper_error("freshness", wrapper_error_category(error), "recovered");
                false
            },
        }
    }

    function warn_impl() -> bool {
        own path = `${ReleaseStore.new().cache}/wrapper.json`;
        if (!baml.fs.exists(path)) {
            return false;
        }
        own release = parse_release<WrapperManifest>(baml.fs.read(path));
        own current = wrapper_version();
        if (!ManagedVersion.new(release.version).is_newer_than(ManagedVersion.new(current))) {
            return false;
        }
        baml.io.eprintln(
            `info: BAML wrapper ${release.version} is now available (currently ${current}) - ${wrapper_update_instructions()}`,
        );
        true
    }

    function refresh() -> null {
        passive_refresh("wrapper", () -> null {
            own store = ReleaseStore.new();
            own text = fetch_text(
                `${store.base}/wrapper.json`,
                timeout_seconds = PASSIVE_REFRESH_TIMEOUT_SECONDS,
            );
            parse_release<WrapperManifest>(text);
            write_atomic(`${store.cache}/wrapper.json`, text);
            null
        }) catch (error) {
            WrapperFailure => {
                record_wrapper_error("refresh", wrapper_error_category(error), "recovered");
                null
            },
        }
    }
}

function wrapper_update_instructions() -> string {
    if (self_update_enabled()) {
        return "update using `baml self-update`";
    }
    if (windows()) {
        return "update using `winget upgrade --id BoundaryML.BAML`";
    }
    if (baml.sys.host_target().includes("apple")) {
        return "update using `brew upgrade baml`";
    }
    "update using your package manager"
}
