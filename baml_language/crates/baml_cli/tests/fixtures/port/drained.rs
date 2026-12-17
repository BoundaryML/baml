struct Countdown {
    left: usize,
}

impl Iterator for Countdown {
    type Item = (usize, bool);

    fn next(&mut self) -> Option<(usize, bool)> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        Some((self.left, self.left % 2 == 0))
    }
}

pub fn drained(text: &str) -> Vec<usize> {
    let mut evens = 0;
    for (n, even) in (Countdown { left: 5 }) {
        if even {
            evens += n;
        }
    }
    let longest = text.lines().map(|s| s.len()).max().unwrap_or(0);
    let shortest = text.lines().map(|s| s.len()).min().unwrap_or(0);
    let mut lens: Vec<usize> = text.lines().map(|s| s.len()).collect();
    lens.sort();
    lens.reverse();
    let total: usize = lens.iter().map(|&n| n * 2).sum();
    let none = "".lines().map(|s| s.len()).max();
    let copied: Vec<usize> = lens.iter().map(|&n| n).collect();
    let top = lens.clone().into_iter().take(2).map(|len| len + 1).sum::<usize>();
    let all = copied.clone().into_iter().take(9).map(|len| len + 1).sum::<usize>();
    vec![
        evens,
        top,
        all,
        longest,
        shortest,
        lens[0],
        total,
        if none.is_none() { 1 } else { 0 },
        copied.len(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_pipelines() {
        assert_eq!(drained("abc\nde\nfghi"), vec![6, 9, 12, 4, 2, 4, 18, 1, 3]);
    }
}
