//! A member of the workspace, whose crates are all ported. The only crate it
//! depends on is `num`, which defines nothing it uses: `binomial` is of
//! `num-integer`, which is one use away, and `num-traits` is two.

pub fn ways(n: u32, k: u32) -> u32 {
    num::integer::binomial(n, k)
}
