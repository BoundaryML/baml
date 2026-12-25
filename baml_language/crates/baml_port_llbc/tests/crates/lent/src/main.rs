//! Statements left in Rust that are lent a value BAML holds whose type is
//! plain data but for the handles in it: it is no handle, and BAML reads
//! its fields before and after. What the handles hold is there after the
//! statements, however they ended, and is dropped once, where Rust drops it.

use keyring::{Key, Ring};

struct Options {
    name: String,
    key: Key,
    spare: Option<Key>,
    limit: u32,
}

struct Config {
    options: Options,
    extra: Vec<Key>,
    label: String,
}

fn options(name: &str, id: u32) -> Options {
    Options {
        name: name.to_string(),
        key: Key::new(id),
        spare: None,
        limit: 10,
    }
}

/// Stays in Rust, and no binding calls it.
fn stamp(options: &Options, by: &dyn Fn(u32) -> u32) -> u32 {
    keyring::turn(&options.key, by) + options.limit + options.spare.as_ref().map_or(0, Key::id)
}

fn stamp_all(config: &Config, by: &dyn Fn(u32) -> u32) -> u32 {
    config.extra.iter().map(|key| keyring::turn(key, by)).sum::<u32>() + config.label.len() as u32
}

fn checked(options: &Options, by: &dyn Fn(u32) -> u32) -> Result<u32, String> {
    let turned = keyring::turn(&options.key, by);
    if turned > options.limit {
        return Err(format!("{} is over {}", options.name, options.limit));
    }
    Ok(turned)
}

fn refit(options: &mut Options, by: &dyn Fn(u32) -> u32) -> Result<(), String> {
    options.limit += 1;
    keyring::recut(&mut options.key, by);
    options.spare = Some(Key::new(options.limit));
    if options.key.id() > 50 {
        return Err(format!("{} is cut too far", options.name));
    }
    options.name.push('!');
    Ok(())
}

fn stamp_with(options: &Options, key: &Key, by: &dyn Fn(u32) -> u32) -> u32 {
    keyring::turn(key, by) + options.limit
}

/// A struct of the function's own is lent whole.
fn whole(id: u32) -> String {
    let options = options("whole", id);
    let stamped = stamp(&options, &|n| n * 2);
    format!("{} {stamped} {} {}", options.name, options.key.id(), options.key.turns())
}

/// A reference into what is lent, made before and read after.
fn named_before(id: u32) -> String {
    let mut options = options("before", id);
    options.spare = Some(Key::new(id + 1));
    let key = &options.key;
    let spare = options.spare.as_ref();
    let stamped = stamp(&options, &|n| n + 1);
    format!(
        "{stamped} {} {} {}",
        key.turns(),
        key.id(),
        spare.map_or(0, |key| key.id())
    )
}

/// Lent through a reference the function was given, twice.
fn through(options: &Options) -> u32 {
    let first = stamp(options, &|n| n);
    let second = stamp(options, &|n| n + first);
    second + options.key.turns()
}

/// A field of a struct is lent, and a list of handles in another.
fn fields(id: u32) -> String {
    let config = Config {
        options: options("fields", id),
        extra: vec![Key::new(id + 1), Key::new(id + 2)],
        label: "label".to_string(),
    };
    let stamped = stamp(&config.options, &|n| n + 3);
    let all = stamp_all(&config, &|n| n);
    let turns: Vec<u32> = config.extra.iter().map(Key::turns).collect();
    format!("{stamped} {all} {turns:?} {}", config.options.key.turns())
}

/// The statements fail: what was lent is there after the error.
fn fails(options: &Options) -> Result<u32, String> {
    let turned = checked(options, &|n| n * 3)?;
    Ok(turned + options.limit)
}

fn failed(id: u32) -> String {
    let options = options("failed", id);
    match fails(&options) {
        Ok(turned) => format!("ok {turned} {}", options.key.turns()),
        Err(error) => format!("{error} {} {}", options.key.id(), options.key.turns()),
    }
}

/// Lent to be written: the handles it has after are the ones Rust left.
fn written(id: u32) -> String {
    let mut options = options("written", id);
    options.spare = Some(Key::new(id + 100));
    let refit = refit(&mut options, &|n| n * 5);
    format!(
        "{refit:?} {} {} {} {}",
        options.name,
        options.limit,
        options.key.id(),
        options.spare.as_ref().map_or(0, |key| key.id())
    )
}

/// The statements return from the function, or go on: what the function
/// owns is dropped when it ends, either way.
fn left(id: u32) -> u32 {
    let options = options("left", id);
    if stamp(&options, &|n| n) > 20 {
        return 1;
    }
    options.key.id() + options.key.turns()
}

/// They fail, and the function with them.
fn left_failing(id: u32) -> Result<u32, String> {
    let options = options("failing", id);
    let turned = checked(&options, &|n| n * 3)?;
    Ok(turned + options.limit)
}

/// Written through a reference the function was given, with a `?`.
fn rewritten(options: &mut Options) -> Result<u32, String> {
    refit(options, &|n| n + 40)?;
    Ok(options.key.id() + options.limit)
}

fn rewrites(id: u32) -> String {
    let mut options = options("rewrites", id);
    let first = rewritten(&mut options);
    let second = rewritten(&mut options);
    format!(
        "{first:?} {second:?} {} {} {}",
        options.name,
        options.limit,
        options.key.id()
    )
}

/// Another parameter of the statements names what is lent, so they are not
/// lent it: the function stays in Rust.
fn reached(id: u32) -> u32 {
    let options = options("reached", id);
    let key = &options.key;
    stamp_with(&options, key, &|n| n + 7) + key.turns()
}

/// A part is moved out and dropped before the statements, which name the
/// struct in text, so they would take all of it: they are not lent what is
/// not all there.
fn parted(id: u32) -> String {
    let mut options = options("parted", id);
    options.spare = Some(Key::new(id + 1));
    let spare = options.spare;
    let spare = spare.map_or(0, |key| key.id());
    let turned = keyring::turn(&options.key, &|n| n + format!("options {}", options.limit).len() as u32);
    format!("{turned} {spare} {}", options.key.turns())
}

/// A handle: it has a parameter, and what makes one stays in Rust. Only
/// statements left in Rust read its fields.
struct Plan<T> {
    ring: Ring<T>,
    key: Key,
    spare: Key,
}

/// Stays in Rust, and no binding calls it.
fn plan(id: u32, by: &dyn Fn(u32) -> u32) -> Plan<Key> {
    Plan {
        ring: Ring::new(Key::new(id)),
        key: Key::new(by(id)),
        spare: Key::new(by(id) + 1),
    }
}

/// The statements move a part of a plan out, to the end of the function:
/// what they leave of it is dropped there, with them.
fn ended(id: u32) -> u32 {
    let plan = plan(id, &|n| n + 1);
    println!("ended {id}");
    let ring = plan.ring;
    let turned = keyring::turn(&plan.key, &|n| n + ring.len() as u32);
    println!("ended turned {turned} {}", plan.spare.id());
    turned
}

/// The function owns a key made after the plan, which Rust drops before
/// what is left of the plan.
fn ended_after(id: u32) -> u32 {
    let plan = plan(id, &|n| n + 1);
    let witness = Key::new(id + 3);
    println!("ended after {}", witness.id());
    let ring = plan.ring;
    let turned = keyring::turn(&plan.key, &|n| n + ring.len() as u32);
    println!("ended turned {turned} {}", plan.spare.id());
    turned
}

/// The function may have given a key away before the statements: when they
/// leave it, it drops the key only if it still has it, after what it made
/// later.
fn given_or_kept(id: u32, give: bool) -> Result<u32, String> {
    let witness = Key::new(id + 100);
    let options = options("given", id);
    if give {
        drop(witness);
    }
    let turned = checked(&options, &|n| n * 3)?;
    println!("given turned {turned}");
    Ok(turned + options.limit)
}

/// The same, where the statements return.
fn given_or_left(id: u32, give: bool) -> u32 {
    let witness = Key::new(id + 100);
    let options = options("or left", id);
    if give {
        println!("gives {}", witness.id());
        drop(witness);
    }
    if stamp(&options, &|n| n) > 20 {
        return 1;
    }
    options.key.id() + options.key.turns()
}

enum Job {
    Turn {
        options: Options,
        witness: Option<Key>,
        limit: u32,
    },
}

/// The fields of what it was given are its own: one it has put elsewhere
/// before the statements is not dropped when they leave.
fn job(job: Job) -> Result<u32, String> {
    match job {
        Job::Turn {
            mut options,
            witness,
            limit,
        } => {
            options.limit = limit;
            let kept = match witness {
                Some(key) if key.id() > 5 => {
                    options.spare = Some(key);
                    1
                }
                _ => 0,
            };
            let turned = checked(&options, &|n| n * 3)?;
            println!("job turned {turned}");
            Ok(turned + kept)
        }
    }
}

/// A block that ends the function drops what is left of a plan where it
/// ends, with its last statements. After a call that never returns, the
/// function drops nothing.
fn ended_in(id: u32, pick: Option<u32>) -> u32 {
    match pick {
        Some(by) => {
            let plan = plan(id, &|n| n + by);
            println!("ended in {id}");
            let ring = plan.ring;
            let turned = keyring::turn(&plan.key, &|n| n + ring.len() as u32);
            if turned > 90 {
                println!("ended at {turned}");
                std::process::exit(0);
            }
            turned + plan.spare.id()
        }
        None => 0,
    }
}

fn turn(id: u32, witness: Option<u32>) -> Job {
    Job::Turn {
        options: options("job", id),
        witness: witness.map(Key::new),
        limit: 10,
    }
}

fn main() {
    println!("{}", whole(3));
    println!("{}", named_before(5));
    let lent = options("through", 7);
    println!("{} {}", through(&lent), lent.key.turns());
    drop(lent);
    println!("{}", fields(11));
    println!("{}", failed(2));
    println!("{}", failed(20));
    println!("{}", written(4));
    println!("{}", written(30));
    println!("{}", rewrites(1));
    println!("{} {}", left(6), left(60));
    println!("{:?} {:?}", left_failing(1), left_failing(8));
    println!("{}", reached(9));
    println!("{}", parted(13));
    println!("{}", ended(40));
    println!("{}", ended_after(50));
    println!("{:?} {:?}", given_or_kept(2, false), given_or_kept(2, true));
    println!("{:?} {:?}", given_or_kept(8, false), given_or_kept(8, true));
    println!("{} {}", given_or_left(6, false), given_or_left(60, true));
    println!("{} {}", given_or_left(6, true), given_or_left(60, false));
    for id in [2, 8] {
        for witness in [None, Some(3), Some(9)] {
            println!("{:?}", job(turn(id, witness)));
        }
    }
    println!("{} {}", ended_in(70, Some(2)), ended_in(71, None));
    let last = Key::new(80);
    println!("{} {}", ended_in(95, Some(1)), last.id());
}
