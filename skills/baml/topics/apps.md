# Building apps

For programs that keep running or that you ship: games, servers, terminal tools, desktop apps.

## Layout

Split an app that needs Rust or has several parts into packages (`baml skill show workspaces`):

```text
packages/rules/     # pure BAML: state and the rules that change it
packages/window/    # the edge: Rust functions (`baml skill show rust`)
apps/game/          # `main`, and the class that connects the two
```

This also keeps the edit loop short. A package that has Rust functions, or depends on one that does, runs only with `--native`, which compiles it first. `baml test -p rules` needs no Rust at all. For a small app with no Rust, one package is enough: use files or namespaces.

## The main loop

- **One function moves the state forward**: `step(state, input, elapsed) -> state`. Pass the time in; don't read a clock inside, or tests can't control it.
- **Scale movement by elapsed time**, not by frame, and cap the step: after a pause, one huge step jumps through walls.
- **State is a union of classes**, one per mode (style rule 20), never `mode: int` with a comment saying what 2 means.
- **Group values that travel together** into a class: a `Position`, not `x`, `y`, `z` through every call.
- **Don't spin.** Sleep for what is left of the frame, or wait for an event.
- Reading a clock: `baml.time.Instant.now()`, then `.elapsed()`.

```baml
const COUNTDOWN_SECONDS: float = 3.0;
const FINISH_LINE: float = 100.0;
const SPEED: float = 25.0;
const LONGEST_STEP_SECONDS: float = 0.05;

// Each phase holds only the data it needs, so a wrong mix can't be built.
class Countdown {
    seconds_left: float,
}

class Racing {
    position: float,
    seconds: float,
}

class Finished {
    seconds: float,
}

type Phase = Countdown | Racing | Finished;

class Input {
    throttle: bool,
    quit: bool,
}

// The rules: old state in, new state out. No clock, no drawing, no I/O.
function step(phase: Phase, input: Input, elapsed: float) -> Phase throws never {
    match (phase) {
        let countdown: Countdown => {
            let seconds_left = countdown.seconds_left - elapsed;
            if (seconds_left > 0.0) {
                Countdown {
                    seconds_left: seconds_left,
                }
            } else {
                Racing {
                    position: 0.0,
                    seconds: 0.0,
                }
            }
        },
        let racing: Racing => {
            let speed = if (input.throttle) { SPEED } else { 0.0 };
            let position = racing.position + speed * elapsed;
            let seconds = racing.seconds + elapsed;
            if (position >= FINISH_LINE) {
                Finished { seconds: seconds }
            } else {
                Racing {
                    position: position,
                    seconds: seconds,
                }
            }
        },
        let finished: Finished => finished,
    }
}

// The outside world, behind an interface: a real window in the app, a fake in tests.
interface Screen {
    function elapsed_seconds(self) -> float throws never;
    function input(self) -> Input throws never;
    function draw(self, phase: Phase) -> void throws never;
}

// The loop only connects the two.
function play(screen: Screen) -> Phase throws never {
    let phase: Phase = Countdown {
        seconds_left: COUNTDOWN_SECONDS,
    };
    while (!(phase is Finished)) {
        let input = screen.input();
        if (input.quit) {
            break;
        }
        // A long pause must not become one giant step.
        let elapsed = screen.elapsed_seconds();
        phase = step(phase, input, if (elapsed > LONGEST_STEP_SECONDS) {
            LONGEST_STEP_SECONDS
        } else {
            elapsed
        });
        screen.draw(phase);
    }
    phase
}

class FakeScreen {
    frames: int,
    quit_after: int,

    implements Screen {
        function elapsed_seconds(self) -> float throws never {
            0.05
        }

        function input(self) -> Input throws never {
            Input {
                throttle: true,
                quit: self.frames >= self.quit_after,
            }
        }

        function draw(self, phase: Phase) -> void throws never {
            self.frames += 1;
        }
    }
}

test "the countdown starts the race" {
    let idle = Input {
        throttle: false,
        quit: false,
    };
    assert.equal(step(Countdown { seconds_left: 0.1 }, idle, 0.2), Racing {
        position: 0.0,
        seconds: 0.0,
    })
}

test "a full race finishes" {
    assert.is_type<Finished>(play(FakeScreen {
        frames: 0,
        quit_after: 1000,
    }));
}

test "quitting stops the loop" {
    assert.is_type<Countdown>(play(FakeScreen {
        frames: 0,
        quit_after: 2,
    }));
}
```

## Tasks and threads

- `spawn` is enough for almost everything: tasks already run in parallel on several threads (`baml skill show concurrency`). Tasks that share an object need `baml.sync.atomic`; to hand values from one to another, use `baml.sync.Channel`.
- `baml.sys.OsThread` is for native code that must stay on one thread, such as a window or an audio device. `OsThread.new(name = "audio")` starts one, `thread.run(() -> { ... })` runs something on it and waits, and `spawn with thread { ... }` doesn't wait. A `spawn` inside does not stay on that thread.
- `baml.sys.OsThread.main()` is the program's first thread, where macOS requires windows to be. It throws when BAML is embedded in another program.
- Don't use an `OsThread` to make code faster.

## Arguments, bytes and sockets

- **`main`'s parameters are the command line.** `function main(frames: int = 60)` gives `--frames`, checks its type, and writes `--help`. Don't parse `baml.sys.argv()` by hand. With `baml run`, put them after `--`: `baml run main -- --frames 5`.
- **Bytes** are `uint8array`, with literals like `b"abc"`: `baml describe uint8array`.
- **Sockets**: `baml.net` has TCP and UDP, `baml.http` has a client and a `Server`. Look there before you write a protocol yourself.

## Running and shipping

```bash
baml run -p game main                # runs in the VM: starts fastest
baml run -p game main --native       # compiles first: needed for Rust functions
baml build -p game -o ./game         # one executable file
```

Run the built binary before you call it done. If it opens a window or plays sound, say which parts you could not see or hear.
