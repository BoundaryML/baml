//! Threads, locks and drops as `ignore`'s parallel walker and ripgrep use
//! them.

use crossbeam_deque::{Stealer, Worker as Deque};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock, Weak};
use std::time::Duration;

#[derive(Default)]
struct Stats {
    visited: u64,
    sum: u64,
    names: Vec<String>,
}

impl std::ops::AddAssign<u64> for Stats {
    fn add_assign(&mut self, n: u64) {
        self.visited += 1;
        self.sum += n;
    }
}

enum Message {
    Work(u64),
    Quit,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Continue,
    Quit,
}

trait Visitor: Send {
    fn visit(&mut self, n: u64) -> State;
}

trait VisitorBuilder<'s> {
    fn build(&mut self) -> Box<dyn Visitor + 's>;
}

type FnVisitor<'s> = Box<dyn FnMut(u64) -> State + Send + 's>;

struct FnBuilder<F> {
    builder: F,
}

impl<'s, F: FnMut() -> FnVisitor<'s>> VisitorBuilder<'s> for FnBuilder<F> {
    fn build(&mut self) -> Box<dyn Visitor + 's> {
        let visitor = (self.builder)();
        Box::new(FnVisitorImp { visitor })
    }
}

struct FnVisitorImp<'s> {
    visitor: FnVisitor<'s>,
}

impl Visitor for FnVisitorImp<'_> {
    fn visit(&mut self, n: u64) -> State {
        (self.visitor)(n)
    }
}

struct Stack {
    index: usize,
    deque: Deque<Message>,
    stealers: Arc<[Stealer<Message>]>,
}

impl Stack {
    fn new_for_each_thread(threads: usize, init: Vec<Message>) -> Vec<Stack> {
        let deques: Vec<Deque<Message>> = std::iter::repeat_with(Deque::new_lifo)
            .take(threads)
            .collect();
        let stealers = Arc::<[Stealer<Message>]>::from(
            deques.iter().map(Deque::stealer).collect::<Vec<_>>(),
        );
        let stacks: Vec<Stack> = deques
            .into_iter()
            .enumerate()
            .map(|(index, deque)| Stack {
                index,
                deque,
                stealers: stealers.clone(),
            })
            .collect();
        init.into_iter()
            .rev()
            .zip(stacks.iter().cycle())
            .for_each(|(m, s)| s.push(m));
        stacks
    }

    fn push(&self, msg: Message) {
        self.deque.push(msg);
    }

    fn pop(&self) -> Option<Message> {
        self.deque.pop().or_else(|| self.steal())
    }

    fn steal(&self) -> Option<Message> {
        let (left, right) = self.stealers.split_at(self.index);
        let right = &right[1..];
        right
            .iter()
            .chain(left.iter())
            .map(|s| s.steal_batch_and_pop(&self.deque))
            .find_map(|s| s.success())
    }
}

/// Visits the numbers below each number, each once, and drops what it was
/// given last.
struct Worker<'s> {
    visitor: Box<dyn Visitor + 's>,
    stack: Stack,
    quit_now: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    stopped: Arc<AtomicUsize>,
}

impl Worker<'_> {
    fn run(mut self) {
        while let Some(n) = self.get_work() {
            if let State::Quit = self.run_one(n) {
                self.quit_now.store(true, Ordering::SeqCst);
            }
        }
    }

    fn run_one(&mut self, n: u64) -> State {
        let state = self.visitor.visit(n);
        if state == State::Continue && n % 2 == 0 {
            for child in [2 * n + 1, 2 * n + 2] {
                if child < 1000 {
                    self.stack.push(Message::Work(child));
                }
            }
        }
        state
    }

    fn get_work(&mut self) -> Option<u64> {
        let mut value = self.stack.pop();
        loop {
            if self.quit_now.load(Ordering::SeqCst) {
                value = Some(Message::Quit);
            }
            match value {
                Some(Message::Work(n)) => return Some(n),
                Some(Message::Quit) => {
                    self.stack.push(Message::Quit);
                    return None;
                }
                None => {
                    if self.active.fetch_sub(1, Ordering::Acquire) == 1 {
                        self.stack.push(Message::Quit);
                        return None;
                    }
                    loop {
                        if let Some(v) = self.stack.pop() {
                            self.active.fetch_add(1, Ordering::Release);
                            value = Some(v);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
        }
    }
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.quit_now.store(true, Ordering::SeqCst);
        }
        self.stopped.fetch_add(1, Ordering::SeqCst);
    }
}

fn visit(threads: usize, builder: &mut dyn VisitorBuilder<'_>) -> usize {
    let quit_now = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(threads));
    let stopped = Arc::new(AtomicUsize::new(0));
    let stacks = Stack::new_for_each_thread(threads, vec![Message::Work(0), Message::Work(5)]);
    let workers: Vec<_> = stacks
        .into_iter()
        .map(|stack| Worker {
            visitor: builder.build(),
            stack,
            quit_now: quit_now.clone(),
            active: active.clone(),
            stopped: stopped.clone(),
        })
        .collect();
    std::thread::scope(|s| {
        let handles: Vec<_> = workers
            .into_iter()
            .map(|worker| s.spawn(|| worker.run()))
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
    stopped.load(Ordering::SeqCst)
}

fn walk<'s, F: FnMut() -> FnVisitor<'s>>(threads: usize, mkf: F) -> usize {
    visit(threads, &mut FnBuilder { builder: mkf })
}

fn searched(threads: usize, limit: Option<u64>) -> String {
    let stats = limit.map(|_| Stats::default()).map(Mutex::new);
    let matched = AtomicBool::new(false);
    let stopped = walk(threads, || {
        let stats = &stats;
        let matched = &matched;
        Box::new(move |n| {
            if let Some(ref locked) = *stats {
                let mut stats = locked.lock().unwrap();
                *stats += n;
                if n % 100 == 0 {
                    stats.names.push(format!("n{n}"));
                }
            }
            if n == 999 {
                matched.store(true, Ordering::SeqCst);
            }
            if limit == Some(n) {
                State::Quit
            } else {
                State::Continue
            }
        })
    });
    let matched = matched.load(Ordering::SeqCst);
    let Some(locked) = stats else {
        return format!("{stopped} stopped, matched: {matched}");
    };
    let mut stats = locked.into_inner().unwrap();
    stats.names.sort();
    let Stats {
        visited,
        sum,
        names,
    } = stats;
    format!("{stopped} stopped, matched: {matched}, {visited} {sum} {names:?}")
}

/// `files_parallel`: one thread shows what the others find, and ends when
/// the last of them drops its sender.
fn listed(threads: usize, most: usize) -> Result<String, String> {
    let (tx, rx) = mpsc::channel::<u64>();
    let show = std::thread::spawn(move || -> Result<Vec<u64>, String> {
        let mut seen = vec![];
        for n in rx.iter() {
            seen.push(n);
            if seen.len() > most {
                return Err(format!("more than {most}"));
            }
        }
        Ok(seen)
    });
    let quit = AtomicBool::new(false);
    let stopped = walk(threads, || {
        let quit = &quit;
        let tx = tx.clone();
        Box::new(move |n| match tx.send(n) {
            Ok(_) => State::Continue,
            Err(_) => {
                quit.store(true, Ordering::SeqCst);
                State::Quit
            }
        })
    });
    drop(tx);
    let mut seen = show.join().unwrap()?;
    seen.sort();
    Ok(format!("{stopped} {} {seen:?}", quit.load(Ordering::SeqCst)))
}

struct Node {
    name: String,
    parent: Option<Arc<Node>>,
}

/// A cache as `ignore::dir` has for the directories above a search.
#[derive(Clone, Default)]
struct Cache {
    built: Arc<RwLock<HashMap<String, Weak<Node>>>>,
    count: Arc<AtomicUsize>,
}

impl Cache {
    fn node(&self, name: &str, parent: Option<Arc<Node>>) -> Arc<Node> {
        let mut built = self.built.write().unwrap();
        if let Some(weak) = built.get(name) {
            if let Some(node) = weak.upgrade() {
                return node;
            }
        }
        self.count.fetch_add(1, Ordering::SeqCst);
        let node = Arc::new(Node {
            name: name.to_owned(),
            parent,
        });
        built.insert(name.to_owned(), Arc::downgrade(&node));
        node
    }

    fn len(&self) -> usize {
        let a = self.built.read().unwrap();
        let b = self.built.read().unwrap();
        a.len().max(b.len())
    }
}

fn cached() -> String {
    let cache = Cache::default();
    let root = cache.node("root", None);
    let mut shown = vec![];
    // A `Weak` keeps its value in BAML, so nothing here drops one that Rust
    // would have to make again.
    let mut nodes = vec![];
    for name in ["a", "b", "a"] {
        let node = cache.clone().node(name, Some(root.clone()));
        let parent = node.parent.as_ref().map_or("", |p| p.name.as_str());
        shown.push(format!("{parent}/{}", node.name));
        nodes.push(node);
    }
    let built = cache.count.load(Ordering::SeqCst);
    format!("{} {built} of {}", shown.join(" "), cache.len())
}

enum Reader {
    Async(Option<std::thread::JoinHandle<String>>),
    Sync(String),
}

impl Reader {
    fn new(text: &str, asynchronous: bool) -> Reader {
        let text = text.to_owned();
        if asynchronous {
            Reader::Async(Some(std::thread::spawn(move || text.to_uppercase())))
        } else {
            Reader::Sync(text)
        }
    }

    fn read_to_end(&mut self) -> String {
        match *self {
            Reader::Async(ref mut handle) => {
                let handle = handle.take().expect("read once");
                handle.join().expect("no panic")
            }
            Reader::Sync(ref text) => text.clone(),
        }
    }
}

fn tried(n: i32) -> Result<i32, String> {
    let thread = std::thread::spawn(move || -> Result<i32, String> {
        if n > 2 {
            return Err(format!("{n} is too much"));
        }
        Ok(n + 1)
    });
    let n = thread.join().unwrap()?;
    Ok(n * 10)
}

#[derive(Clone)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn add(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_owned());
    }
}

struct Noisy {
    name: &'static str,
    log: Log,
    inner: Option<Box<Quiet>>,
}

impl Noisy {
    fn new(name: &'static str, log: &Log) -> Noisy {
        Noisy {
            name,
            log: log.clone(),
            inner: None,
        }
    }

    fn with(mut self, inner: Quiet) -> Noisy {
        self.inner = Some(Box::new(inner));
        self
    }
}

impl Drop for Noisy {
    fn drop(&mut self) {
        self.log.add(&format!("-{}", self.name));
    }
}

struct Quiet(Log);

impl Drop for Quiet {
    fn drop(&mut self) {
        self.0.add("-inner");
    }
}

enum Held {
    One(Noisy),
    Many(Vec<Noisy>),
    Nothing,
}

fn kept(n: usize, log: &Log) -> Option<Noisy> {
    let first = Noisy::new("first", log);
    let _second = Noisy::new("second", log);
    if n == 0 {
        return None;
    }
    if n == 1 {
        return Some(first);
    }
    drop(first);
    log.add("last");
    Some(Noisy::new("third", log))
}

trait Named {
    fn name(&self) -> String;
}

impl Named for Noisy {
    fn name(&self) -> String {
        self.name.to_owned()
    }
}

impl Named for u32 {
    fn name(&self) -> String {
        format!("number {self}")
    }
}

fn describe(x: &dyn Named, log: &Log) {
    log.add(&x.name());
}

fn objects() -> String {
    let log = Log(Arc::new(Mutex::new(vec![])));
    let named: Vec<Box<dyn Named>> = vec![
        Box::new(Noisy::new("a", &log)),
        Box::new(7),
        Box::new(Noisy::new("b", &log).with(Quiet(log.clone()))),
    ];
    for x in &named {
        describe(x.as_ref(), &log);
    }
    drop(named);
    let mine = Noisy::new("mine", &log);
    let mut calls: Vec<Box<dyn FnMut() -> usize>> = vec![];
    let mut count = 0;
    calls.push(Box::new(move || {
        count += 1;
        mine.log.add(mine.name);
        count
    }));
    calls.push(Box::new(|| 10));
    let sum: usize = calls.iter_mut().map(|f| f() + f()).sum();
    log.add(&sum.to_string());
    calls.clear();
    log.add("end");
    let lines = log.0.lock().unwrap();
    lines.join(" ")
}

fn dropped() -> String {
    let log = Log(Arc::new(Mutex::new(vec![])));
    for n in 0..3 {
        let kept = kept(n, &log);
        log.add(&format!("{n}: {}", kept.as_ref().map_or("none", |k| k.name)));
    }
    for held in [
        Held::Many(vec![Noisy::new("a", &log), Noisy::new("b", &log)]),
        Held::Nothing,
        Held::One(Noisy::new("outer", &log).with(Quiet(log.clone()))),
    ] {
        match &held {
            Held::One(x) => log.add(x.name),
            Held::Many(xs) => log.add(&xs.len().to_string()),
            Held::Nothing => log.add("nothing"),
        }
    }
    let mut slot = Noisy::new("old", &log);
    log.add(slot.name);
    slot = Noisy::new("new", &log);
    log.add(slot.name);
    drop(slot);
    let lines = log.0.lock().unwrap();
    lines.join(" ")
}

fn main() {
    println!("{}", searched(4, Some(5000)));
    println!("{}", searched(1, Some(5000)));
    println!("{}", searched(3, None));
    for (threads, most) in [(4, 100), (1, 100), (3, 5)] {
        match listed(threads, most) {
            Ok(text) => println!("{text}"),
            Err(e) => println!("error: {e}"),
        }
    }
    println!("{}", cached());
    println!("{}", Reader::new("async", true).read_to_end());
    println!("{}", Reader::new("sync", false).read_to_end());
    for n in [1, 3] {
        match tried(n) {
            Ok(n) => println!("{n}"),
            Err(e) => println!("error: {e}"),
        }
    }
    println!("{}", dropped());
    println!("{}", objects());
}
