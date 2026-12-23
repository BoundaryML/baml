rust function first_word(user: library.objects.User) -> string

rust function keep(counter: library.classes.Counter) -> library.classes.Counter

rust function rename_team(team: library.objects.Team) -> library.objects.Team

//rust:async
rust function shout(f: (string) -> string) -> string

testset "types of another package" {
    test "BAML classes" {
        let ada = library.objects.user("Ada Lovelace");
        assert.equal(first_word(ada), "Ada");
        let team = library.objects.Team {
            name: "old",
            members: [ada],
        };
        let renamed = rename_team(team);
        assert.equal(renamed.name, "old (1)")
    }
    test "Rust classes" {
        let counter = library.classes.Counter.start(3);
        assert.equal(keep(counter).next(), 3);
        assert.equal(counter.next(), 4)
    }
    test "functions of both packages" {
        assert.equal(shout((text) -> { library.values.shout(text) }), "HELLO")
    }
}
