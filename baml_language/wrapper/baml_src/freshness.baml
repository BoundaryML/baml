// Share scheduling between toolchain channels and the independently versioned wrapper.
function passive_refresh(name: string, refresh: () -> null) -> null {
    let config = document(config_path());
    if let update: baml.toml.Table = table_at(config, "update", config_path()) {
        match (update.items.get("auto_check")) {
            null | true => {},
            _ => {
                return null;
            },
        }
    }
    let cache = ReleaseStore.new().cache;
    baml.fs.mkdir(cache, baml.fs.MkdirOptions { recursive: true });
    let marker = `${cache}/${name}.last-check`;
    let lock = try_lock(`${marker}.lock`) ?? return null;
    defer {
        lock.close();
    }
    let checked = if (baml.fs.exists(marker)) {
        bigint.parse(baml.fs.read(marker)) catch (error) {
            baml.errors.ParseError => null,
        }
    } else {
        null
    };
    if let checked: bigint = checked {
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
        WrapperFreshness.warn_impl($trace = trace
            .span(inputs = false, output = false, error = false)) catch (error) {
            WrapperFailure => {
                record_wrapper_error(
                    "freshness",
                    wrapper_error_category(error, $trace = trace.hidden()),
                    "recovered",
                );
                false
            },
        }
    }

    function warn_impl() -> bool {
        let path = `${ReleaseStore.new().cache}/wrapper.json`;
        if (!baml.fs.exists(path)) {
            return false;
        }
        let release = parse_release<WrapperManifest>(baml.fs.read(path));
        let current = trace
            .current_context()
            .metadata["baml.ctx.app_version"]
            .to_string();
        if (!ManagedVersion.new(release.version).is_newer_than(ManagedVersion.new(current))) {
            return false;
        }
        baml.io.eprintln(
            `warning: BAML wrapper ${current} is outdated (${release.version} available). ${wrapper_update_instructions()}`,
        );
        true
    }

    function refresh() -> null {
        passive_refresh(
            "wrapper",
            () -> null {
                let store = ReleaseStore.new();
                let text = fetch_text(
                    `${store.base}/wrapper.json`,
                    timeout_seconds = PASSIVE_REFRESH_TIMEOUT_SECONDS,
                );
                parse_release<WrapperManifest>(text);
                write_atomic(`${store.cache}/wrapper.json`, text);
                null
            },
            $trace = trace.span(inputs = false, output = false, error = false),
        ) catch (error) {
            WrapperFailure => {
                record_wrapper_error(
                    "refresh",
                    wrapper_error_category(error, $trace = trace.hidden()),
                    "recovered",
                );
                null
            },
        }
    }
}

function wrapper_update_instructions() -> string {
    if (self_update_enabled()) {
        return "Update it with baml self update.";
    }
    if (windows()) {
        return "Update BAML with your package manager (WinGet: winget upgrade --id BoundaryML.BAML).";
    }
    if (baml.sys.host_target().includes("apple")) {
        return "Update BAML with your package manager (Homebrew: brew upgrade baml).";
    }
    "Update BAML with your package manager (Arch Linux: sudo pacman -Syu baml)."
}
