global MAX_ITEMS = 7;
global CURRENCIES = ["USD", "EUR"];
global sold = baml.sync.Mutex.new(0);

function sell() -> void throws never {
    sold.with((count) -> {
        count += 1;
    });
}

function run_case() -> string throws baml.sync.ChannelClosed {
    own ch = baml.sync.Channel.new<int>();
    own tx = ch.sender();
    own prices = [10, 20];

    global_spawn |own prices, own tx| {
        sell();
        tx.send(own prices[0] + prices[1] + MAX_ITEMS + CURRENCIES.length());
    };

    sell();
    own from_bg = ch.recv();
    own count_val = sold.with((c) -> { c });

    from_bg.to_string() + "|" + count_val.to_string()
}

test "global and global_spawn" {
    assert.equal(run_case(), "39|2")
}
