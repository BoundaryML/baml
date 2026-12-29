testset "wrapper self-update alias" {
    test "self-update parses as a wrapper command with the existing telemetry label" {
        let matches = WrapperCli.command().try_get_matches_from(["self-update"]);
        assert.equal(matches.subcommand_name(), "self-update");
        assert.equal(WrapperCli.command_name(["self-update"]), "baml self update");
        assert.equal(
            WrapperCli.command_name(["self-update", "--help"]),
            "baml self update",
        );
        assert.equal(
            WrapperCli.command_name(["help", "self-update"]),
            "baml self update",
        );
    }
}
