class Event {
    value: int,
}

type EventStream = Event[];

interface Live {
    function events(self) -> EventStream throws never;
}

class Fixture {
    implements Live {
        function events(self) -> EventStream throws never {
            [Event { value: 2 }, Event { value: 3 }]
        }
    }
}

function total(live: Live) -> int throws never {
    own sum = 0;
    for (borrow event in live.events()) {
        sum += event.value;
    }
    sum
}

test "interface method array alias is iterable" {
    assert.equal(total(Fixture {  }), 5)
}
