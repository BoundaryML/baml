#[derive(Clone, Copy, Debug)]
struct Term {
    byte: u8,
}

#[derive(Clone, Debug)]
enum Shape {
    Dot,
    Line(Vec<u32>),
    Named { label: String, term: Option<Term> },
}

#[derive(Clone, Debug)]
struct Matcher {
    term: Option<Term>,
    shapes: Vec<Shape>,
    every: bool,
    nested: Option<Box<Matcher>>,
}

struct Counter {
    hits: Vec<u32>,
}

impl Clone for Counter {
    fn clone(&self) -> Counter {
        Counter { hits: vec![self.hits.len() as u32] }
    }
}

fn total(shapes: &[Shape]) -> u32 {
    let mut sum = 0;
    for shape in shapes {
        sum += match *shape {
            Shape::Dot => 1,
            Shape::Line(ref xs) => xs.len() as u32 * 10,
            Shape::Named { ref label, ref term } => {
                label.len() as u32
                    + match *term {
                        Some(t) => t.byte as u32 * 100,
                        None => 1000,
                    }
            }
        };
    }
    sum
}

pub fn clones(seed: u32) -> Vec<u32> {
    let mut original = Matcher {
        term: Some(Term { byte: 1 }),
        shapes: vec![
            Shape::Dot,
            Shape::Line(vec![seed, seed]),
            Shape::Named { label: "n".to_string(), term: None },
        ],
        every: false,
        nested: None,
    };
    original.nested = Some(Box::new(original.clone()));
    let mut copy = original.clone();
    copy.every = true;
    copy.term = None;
    copy.shapes.push(Shape::Dot);
    if let Shape::Line(ref mut xs) = copy.shapes[1] {
        xs.push(seed);
    }
    let mut term = original.term.clone().unwrap();
    term.byte = 7;
    let counter = Counter { hits: vec![1, 2, 3] };
    let counted = counter.clone();
    let terms: Vec<Option<Term>> = vec![Some(Term { byte: 2 }), None];
    let mut copied_terms = terms.clone();
    copied_terms[0] = None;
    let nested = original.nested.clone().unwrap();
    let mut digits = vec![
        total(&original.shapes),
        total(&copy.shapes),
        total(&nested.shapes),
        original.term.unwrap().byte as u32,
        term.byte as u32,
        counted.hits[0],
        copied_terms.len() as u32,
    ];
    if original.every || terms[0].is_none() || copied_terms[0].is_some() {
        digits.push(0);
    }
    digits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_independent() {
        assert_eq!(clones(4), vec![1022, 1033, 1022, 1, 7, 3, 2]);
    }
}
