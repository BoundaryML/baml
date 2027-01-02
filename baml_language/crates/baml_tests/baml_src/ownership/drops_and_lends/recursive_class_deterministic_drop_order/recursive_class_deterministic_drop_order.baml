class Log {
    tag: string,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("log:" + self.tag);
            });
        }
    }
}

class TreeNode {
    name: string,
    events: baml.sync.Mutex<string[]>,
    cb: (int) -> int throws never,
    children: TreeNode[],
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.events.with((ev) -> {
                ev.push("node:" + self.name);
            });
        }
    }
}

function make_cb(own log: Log) -> (int) -> int throws never {
    (x: int) -> |own log| {
        own _ = log.tag;
        x + 1
    }
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);
    {
        own leaf1 = TreeNode {
            name: "L1",
            events: events.clone(),
            cb: make_cb(own Log {
                tag: "c1",
                events: events.clone(),
            }),
            children: [],
        };
        own leaf2 = TreeNode {
            name: "L2",
            events: events.clone(),
            cb: make_cb(own Log {
                tag: "c2",
                events: events.clone(),
            }),
            children: [],
        };
        own tree = TreeNode {
            name: "R",
            events: events.clone(),
            cb: make_cb(own Log {
                tag: "cr",
                events: events.clone(),
            }),
            children: [own leaf1, own leaf2],
        };
        own _ = (tree.cb)(1);
    }
    events.with((ev) -> { ev.join(",") })
}

test "recursive class deterministic drop order" {
    assert.equal(run_case(), "node:R,log:cr,node:L1,log:c1,node:L2,log:c2")
}
