fn total(words: &[&str]) -> usize {
    words
        .windows(2)
        .map(|w| versions::distances(w[0], w[1]).old)
        .sum()
}

fn main() {
    println!("{}", versions::chosen());
    let d = versions::distances("kitten", "sitting");
    println!("{} {}", d.old, d.new);
    println!("{}", total(&["flag", "flags", "lag"]));
    println!("{:?} {:?}", old::hamming("ab", "ac"), strsim::hamming("ab", "a").is_err());
}
