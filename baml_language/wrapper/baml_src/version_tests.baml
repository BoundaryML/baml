testset "wrapper version precedence" {
    test "SemVer precedence handles numeric components and prereleases" {
        let ordered = [
            "0.4.0-alpha",
            "0.4.0-alpha.1",
            "0.4.0-alpha.2",
            "0.4.0-alpha.10",
            "0.4.0-alpha.beta",
            "0.4.0-beta",
            "0.4.0-beta.2",
            "0.4.0-beta.11",
            "0.4.0-rc.1",
            "0.4.0",
            "0.4.1",
            "0.10.0",
            "1.0.0",
        ];
        let index = 1;
        while (index < ordered.length()) {
            let previous = ManagedVersion.new(ordered[index - 1]);
            let next = ManagedVersion.new(ordered[index]);
            assert.is_true(next.is_newer_than(previous));
            assert.is_true(!previous.is_newer_than(next));
            assert.is_true(!next.is_newer_than(next));
            index += 1;
        }
    }

    test "build metadata does not change precedence" {
        let a = ManagedVersion.new("0.4.0+local.123");
        let b = ManagedVersion.new("0.4.0+release.456");
        assert.is_true(!a.is_newer_than(b));
        assert.is_true(!b.is_newer_than(a));
    }
}
