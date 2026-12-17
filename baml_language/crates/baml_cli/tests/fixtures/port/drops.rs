use std::mem;

pub enum Node {
    Leaf(i64),
    Pair(Box<Tree>, Box<Tree>),
    List(Vec<Tree>),
}

pub struct Tree {
    node: Node,
}

// Drops deep trees with an explicit stack instead of recursion. Nothing
// outside the tree can observe it.
impl Drop for Tree {
    fn drop(&mut self) {
        if let Node::Leaf(_) = self.node {
            return;
        }
        let mut stack = vec![mem::replace(&mut self.node, Node::Leaf(0))];
        while let Some(node) = stack.pop() {
            match node {
                Node::Leaf(_) => {}
                Node::Pair(mut a, mut b) => {
                    stack.push(mem::replace(&mut a.node, Node::Leaf(0)));
                    stack.push(mem::replace(&mut b.node, Node::Leaf(0)));
                }
                Node::List(mut items) => {
                    for item in items.iter_mut() {
                        stack.push(mem::replace(&mut item.node, Node::Leaf(0)));
                    }
                }
            }
        }
    }
}

fn leaf(n: i64) -> Tree {
    Tree { node: Node::Leaf(n) }
}

fn sum(tree: &Tree) -> i64 {
    match tree.node {
        Node::Leaf(n) => n,
        Node::Pair(ref a, ref b) => sum(a) + sum(b),
        Node::List(ref items) => {
            let mut total = 0;
            for item in items {
                total += sum(item);
            }
            total
        }
    }
}

pub fn total(n: i64) -> i64 {
    let tree = Tree {
        node: Node::Pair(
            Box::new(leaf(n)),
            Box::new(Tree {
                node: Node::List(vec![leaf(1), leaf(2)]),
            }),
        ),
    };
    sum(&tree)
}

#[test]
fn sums_tree() {
    assert_eq!(total(4), 7);
}
