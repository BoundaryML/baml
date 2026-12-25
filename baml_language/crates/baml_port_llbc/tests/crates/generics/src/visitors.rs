//! A visitor over a tree and a parser behind `Borrow`, as `regex_syntax` has
//! them: a limiter that is generic over how it holds the parser is handed on
//! through functions that port as they are.

use std::borrow::Borrow;

pub struct Parser {
    limit: u32,
}

struct ParserI<'s, P> {
    parser: P,
    pattern: &'s str,
}

pub enum Tree {
    Leaf(char),
    Group(Box<Tree>),
    Both(Vec<Tree>),
}

trait Visitor {
    type Output;
    type Err;

    fn finish(self) -> Result<Self::Output, Self::Err>;

    fn visit_pre(&mut self, _tree: &Tree) -> Result<(), Self::Err> {
        Ok(())
    }

    fn visit_group(&mut self, _tree: &Tree) -> Result<(), Self::Err> {
        Ok(())
    }
}

struct Walker {
    steps: usize,
}

fn visit<V: Visitor>(tree: &Tree, visitor: V) -> Result<V::Output, V::Err> {
    Walker { steps: 0 }.visit(tree, visitor)
}

impl Walker {
    fn visit<V: Visitor>(&mut self, tree: &Tree, mut visitor: V) -> Result<V::Output, V::Err> {
        let mut stack = vec![tree];
        while let Some(tree) = stack.pop() {
            visitor.visit_pre(tree)?;
            match tree {
                Tree::Leaf(_) => {}
                Tree::Group(inner) => {
                    self.group(inner, &mut visitor)?;
                    stack.push(inner);
                }
                Tree::Both(all) => stack.extend(all.iter().rev()),
            }
        }
        visitor.finish()
    }

    fn group<V: Visitor>(&mut self, tree: &Tree, visitor: &mut V) -> Result<(), V::Err> {
        self.steps += 1;
        visitor.visit_group(tree)
    }
}

impl<'s, P: Borrow<Parser>> ParserI<'s, P> {
    fn parser(&self) -> &Parser {
        self.parser.borrow()
    }

    fn error(&self, depth: u32) -> String {
        format!("{} is deeper than {depth}", self.pattern)
    }

    fn parse(&self) -> Result<Tree, String> {
        let mut stack = vec![vec![]];
        for c in self.pattern.chars() {
            match c {
                '(' => stack.push(vec![]),
                ')' => {
                    let inner = Tree::Both(stack.pop().ok_or("unopened")?);
                    let outer = stack.last_mut().ok_or("unopened")?;
                    outer.push(Tree::Group(Box::new(inner)));
                }
                c => stack.last_mut().ok_or("unopened")?.push(Tree::Leaf(c)),
            }
        }
        let tree = Tree::Both(stack.pop().ok_or("unopened")?);
        Limiter { p: self, depth: 0 }.check(&tree)?;
        Ok(tree)
    }
}

struct Limiter<'p, 's, P> {
    p: &'p ParserI<'s, P>,
    depth: u32,
}

impl<P: Borrow<Parser>> Limiter<'_, '_, P> {
    fn check(self, tree: &Tree) -> Result<u32, String> {
        visit(tree, self)
    }

    fn increment(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > self.p.parser().limit {
            return Err(self.p.error(self.p.parser().limit));
        }
        Ok(())
    }
}

impl<P: Borrow<Parser>> Visitor for Limiter<'_, '_, P> {
    type Output = u32;
    type Err = String;

    fn finish(self) -> Result<u32, String> {
        Ok(self.depth)
    }

    fn visit_group(&mut self, _tree: &Tree) -> Result<(), String> {
        self.increment()
    }
}

/// Counts the leaves.
struct Leaves(usize);

impl Visitor for Leaves {
    type Output = usize;
    type Err = ();

    fn finish(self) -> Result<usize, ()> {
        Ok(self.0)
    }

    fn visit_pre(&mut self, tree: &Tree) -> Result<(), ()> {
        if let Tree::Leaf(c) = tree {
            self.0 += c.len_utf8();
        }
        Ok(())
    }
}

impl Parser {
    fn parse(&mut self, pattern: &str) -> Result<Tree, String> {
        ParserI { parser: self, pattern }.parse()
    }
}

pub fn run() {
    let mut parser = Parser { limit: 2 };
    for pattern in ["ab(c)", "(a(b))c", "(a(b(c)))", "a)b"] {
        match parser.parse(pattern) {
            Ok(tree) => println!("{pattern} {:?}", visit(&tree, Leaves(0))),
            Err(e) => println!("{e}"),
        }
    }
}
