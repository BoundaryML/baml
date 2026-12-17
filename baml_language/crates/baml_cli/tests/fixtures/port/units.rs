struct Parser {
    depth: usize,
    log: Vec<usize>,
}

impl Parser {
    fn note(&mut self, v: usize) {
        self.log.push(v);
    }

    fn push(&mut self, limit: usize) -> Result<(), usize> {
        if self.depth >= limit {
            return Err(self.depth);
        }
        self.depth += 1;
        Ok(self.note(self.depth))
    }

    fn fill(&mut self, n: usize, limit: usize) -> Result<(), usize> {
        let mut i = 0;
        while i < n {
            self.push(limit)?;
            i += 1;
        }
        Ok(())
    }
}

fn run(n: usize) -> usize {
    let mut p = Parser {
        depth: 0,
        log: vec![],
    };
    let status = match p.fill(n, 3) {
        Ok(()) => 0,
        Err(depth) => 100 + depth,
    };
    let mut q = Parser {
        depth: 0,
        log: vec![],
    };
    q.fill(1, 3).unwrap();
    status + p.log.len() * 10 + q.depth * 1000
}

#[test]
fn drops_unit_payloads() {
    assert_eq!(run(2), 20 + 1000);
    assert_eq!(run(5), 103 + 30 + 1000);
}
