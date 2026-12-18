//! A member of the workspace, whose crates are all ported. `num-integer` is
//! one crate away from it and `num-traits` two.

pub fn ways(n: u32, k: u32) -> u32 {
    num_integer::binomial(n, k)
}
