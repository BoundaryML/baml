//! A crate kept in Rust whose macro writes the methods of each type in an
//! anonymous `const _` block, as `bitflags` and the derives of `serde` do.

pub trait Named {
    fn name(&self) -> String;
    fn of(bits: u32) -> Self;
}

macro_rules! flags {
    ($name:ident { $($flag:ident = $bit:expr),* }) => {
        pub struct $name(u32);

        const _: () = {
            impl $name {
                pub fn from_bits(bits: u32) -> $name {
                    $name(bits & $name::all())
                }

                pub fn bits(&self) -> u32 {
                    self.0
                }

                pub fn contains(&self, other: &$name) -> bool {
                    self.0 & other.0 == other.0
                }

                pub fn with(&self, other: &$name) -> $name {
                    $name(self.0 | other.0)
                }

                fn all() -> u32 {
                    0 $(| $bit)*
                }
            }

            impl Named for $name {
                fn name(&self) -> String {
                    let mut names: Vec<&str> = vec![];
                    $(if self.0 & $bit != 0 {
                        names.push(stringify!($flag));
                    })*
                    names.join("|")
                }

                fn of(bits: u32) -> $name {
                    $name::from_bits(bits)
                }
            }
        };
    };
}

flags!(Access { READ = 1, WRITE = 2, RUN = 4 });
flags!(Mode { QUIET = 1, DRY = 2 });
