// ownership: checked
//
// Two tasks take two locks, each in another order.

function meet(here: baml.Mutex<int>) -> void {
    {
        borrow mut n = here.lock();
        n += 1;
    }
    while (here.lock() < 2) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    }
}

function cross(first: baml.Mutex<int>, second: baml.Mutex<int>, here: baml.Mutex<int>) -> void {
    borrow mut a = first.lock();
    meet(here);
    borrow mut b = second.lock();
    a += b;
}

function main() -> void {
    own a = baml.Mutex.new(1);
    own b = baml.Mutex.new(2);
    own here = baml.Mutex.new(0);
    own how = {
        scope {
            spawn { cross(a, b, here) };
            spawn { cross(b, a, here) };
        }
        "done"
    } catch_all (e) {
        baml.panics.Stuck => "stuck",
        _ => "another error",
    };
    baml.io.println(how);
    baml.io.println((a.lock() + b.lock()).to_string());
}
