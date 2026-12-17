#[derive(Clone, Debug)]
struct Props {
    names: Vec<String>,
    depth: u32,
}

#[derive(Clone, Debug)]
enum Tree {
    Leaf(u32),
    Node(Box<Tree>, Box<Tree>),
}

fn sum(tree: &Tree) -> u32 {
    match tree {
        Tree::Leaf(n) => *n,
        Tree::Node(a, b) => sum(a) + sum(b),
    }
}

/// Clones of boxed values are independent of the originals.
pub fn clones() -> String {
    let props = Box::new(Props { names: vec!["a".to_string()], depth: 1 });
    let mut copy = props.clone();
    copy.names.push("b".to_string());
    copy.depth += 1;

    let number = Box::new(7u32);
    let mut other = number.clone();
    *other += 1;

    let bytes: Box<[u8]> = vec![1, 2, 3].into_boxed_slice();
    let mut more = bytes.clone();
    more[0] = 9;

    let text: Box<str> = "hi".into();
    let same = text.clone();

    let tree = Tree::Node(Box::new(Tree::Leaf(1)), Box::new(Tree::Node(Box::new(Tree::Leaf(2)), Box::new(Tree::Leaf(3)))));
    let mut grown = tree.clone();
    if let Tree::Node(ref mut left, _) = grown {
        **left = Tree::Leaf(10);
    }

    format!(
        "{}:{} {}:{} {} {} {:?} {:?} {} {} {}",
        props.names.len(),
        props.depth,
        copy.names.len(),
        copy.depth,
        number,
        other,
        bytes,
        more,
        same,
        sum(&tree),
        sum(&grown)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_are_independent() {
        assert_eq!(clones(), "1:1 2:2 7 8 [1, 2, 3] [9, 2, 3] hi 6 15");
    }
}
