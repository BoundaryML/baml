// Each VM thread caches which impl of an interface a type uses. These tests
// warm that cache, change the impls it answered for, and check that dispatch
// follows: a collection that moves the runtime class a cached answer names,
// and a builder's witness registered while answers are warm.

// ─── a collection keeps warm answers about live runtime classes ──────────────

interface IrcBadge {
    label: string
    function shout(self) -> string throws never { self.label + "!" }
}

function irc_badge(label: string) -> IrcBadge {
    let minted = reflect.Class.new(
        "Badge",
        { "label": string.type() },
        implementations = [reflect.Interface.implementation<IrcBadge>().field("label")],
    );
    let type Badge = minted;
    let badge: Badge = baml.json.to<Badge>({ "label": label });
    match (badge) {
        let b: IrcBadge => b.clone(),
        _ => throw "the minted class does not implement IrcBadge",
    }
}

function irc_shout_many(badge: IrcBadge, n: int) -> int {
    let total = 0;
    for (let i = 0; i < n; i += 1) {
        total += badge.shout().length() + badge.label.length();
    }
    total
}

test "warm_dispatch_on_a_runtime_class_survives_collection" {
    let badge = irc_badge("gold");
    assert.equal(irc_shout_many(badge, 100), 900)
    // Churn the young heap so the minted class, its witness and the badge
    // move, then collect everything.
    for (let round = 0; round < 3; round += 1) {
        let garbage: string[][] = [];
        for (let i = 0; i < 2000; i += 1) {
            garbage.push(["x", "y", "z"]);
        }
        baml.sys.collect_garbage();
    }
    assert.equal(irc_shout_many(badge, 100), 900)
    // A class minted after the collection gets its own answers.
    assert.equal(irc_shout_many(irc_badge("tin"), 10), 70)
}

// ─── a builder's witness lands while answers are warm ────────────────────────

interface IrcGate {}

interface IrcPick {
    function pick(self) -> string throws never { "picked" }
}

implements<T extends IrcGate> IrcPick for T {}

class IrcStaticGate {
    implements IrcGate {}
}

function irc_pick_of(value: unknown) -> string {
    match (value) {
        let p: IrcPick => p.pick(),
        _ => "none",
    }
}

test "a_builder_witness_registered_with_warm_answers_dispatches" {
    // Warm the blanket rule's answers through a static implementor.
    for (let i = 0; i < 50; i += 1) {
        assert.equal(irc_pick_of(IrcStaticGate {}), "picked")
    }
    assert.equal(irc_pick_of(1), "none")
    let builder = reflect.Class.builder("Gated");
    let built = builder.build(implementations = [reflect.Interface.implementation<IrcGate>()]);
    let type Gated = built;
    let gated: Gated = baml.json.to<Gated>({});
    assert.equal(irc_pick_of(gated), "picked")
    assert.is_true(built.as_type().implements(reflect.Type.of<IrcPick>()))
    assert.equal(irc_pick_of(IrcStaticGate {}), "picked")
}
