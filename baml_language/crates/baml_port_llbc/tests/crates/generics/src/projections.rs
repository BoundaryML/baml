//! An iterator whose items are a projection of its own type: finding the
//! type of `I` needs that of `<I as Tr>::A`, which needs `I`.

pub trait Tr {
    type A;
}

struct Steps(u32);

impl Tr for Steps {
    type A = u32;
}

impl Iterator for Steps {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        (self.0 < 3).then(|| {
            self.0 += 1;
            self.0
        })
    }
}

fn total<I>(it: I) -> u32
where
    I: Tr + Iterator<Item = <I as Tr>::A>,
    <I as Tr>::A: Into<u32>,
{
    it.map(Into::into).sum()
}

pub fn check() {
    println!("{}", total(Steps(0)));
}
