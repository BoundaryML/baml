use std::rc::Rc;
use std::sync::Arc;

enum Node {
    Leaf(usize),
    Add(Box<Node>, Box<Node>),
    Scale(usize, Box<Node>),
}

fn eval(node: &Node) -> usize {
    match node {
        Node::Leaf(n) => *n,
        Node::Add(a, b) => eval(a) + eval(b),
        Node::Scale(k, inner) => k * eval(inner),
    }
}

struct Config {
    base: usize,
}

struct Worker {
    config: Arc<Config>,
    offset: usize,
}

fn total(workers: &[Worker]) -> usize {
    let mut sum = 0;
    for w in workers {
        sum += w.config.base + w.offset;
    }
    sum
}

fn build(base: usize) -> usize {
    let tree = Node::Add(
        Box::new(Node::Leaf(base)),
        Box::new(Node::Scale(3, Box::new(Node::Leaf(2)))),
    );
    let shared = Arc::new(Config { base });
    let workers = vec![
        Worker {
            config: Arc::clone(&shared),
            offset: 1,
        },
        Worker {
            config: shared.clone(),
            offset: 2,
        },
    ];
    let counted = Rc::new(eval(&tree));
    eval(&tree) + total(&workers) + *counted
}

#[test]
fn box_recursion_and_shared_ownership() {
    assert_eq!(build(4), 10 + 11 + 10);
    assert_eq!(build(0), 6 + 3 + 6);
}
