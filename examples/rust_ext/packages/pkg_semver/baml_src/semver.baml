class SemverError {
    message: string,
}

class VersionInfo {
    major: int,
    minor: int,
    patch: int,
    pre: string,
}

class ReleaseTag {
    tag: string,
    rust function is_prerelease(self) -> bool throws SemverError
}

rust function parse_version(raw: string) -> VersionInfo throws SemverError

rust function satisfies(version: string, requirement: string) -> bool throws SemverError

function main(version: string = "2.4.1", requirement: string = ">=2.0.0, <3.0.0") -> string {
    let info = parse_version(version) catch (e) {
        SemverError => {
            return "bad version: " + e.message;
        },
    };
    let ok = satisfies(version, requirement) catch (e) {
        SemverError => {
            return "bad req: " + e.message;
        },
    };
    let ok_s = if (ok) { "true" } else { "false" };
    "v"
        + info.major.to_string()
        + "."
        + info.minor.to_string()
        + "."
        + info.patch.to_string()
        + " satisfies="
        + ok_s
}

test "pkg_semver parses versions and checks constraints" {
    let info = parse_version("1.2.3-rc.1") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.equal(info.major, 1);
    assert.equal(info.minor, 2);
    assert.equal(info.patch, 3);
    assert.equal(info.pre, "rc.1");

    let ok = satisfies("1.5.0", "^1.2.0") catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.is_true(ok);

    let r = ReleaseTag {
        tag: "1.2.3-alpha.1",
    };
    let is_pre = r.is_prerelease() catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.is_true(is_pre);
}
