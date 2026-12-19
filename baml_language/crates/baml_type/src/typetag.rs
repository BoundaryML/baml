use borsh::{BorshDeserialize, BorshSerialize};

pub const INT: i64 = 0;

pub const STRING: i64 = 1;

pub const BOOL: i64 = 2;

pub const NULL: i64 = 3;

pub const FLOAT: i64 = 4;

pub const ENUM: i64 = 5;

pub const LIST: i64 = 6;

pub const MAP: i64 = 7;

pub const FUNCTION: i64 = 8;

pub const FUTURE: i64 = 9;

pub const TYPE: i64 = 10;

pub const UINT8ARRAY: i64 = 12;

pub const BIGINT: i64 = 13;

pub const TUPLE: i64 = 14;

pub const CLASS_BASE: i64 = 100;

pub const UNKNOWN: i64 = -1;

pub const PANIC: i64 = -2;

const STATIC_BITS: u32 = 47;

pub const DYNAMIC_BASE: i64 = CLASS_BASE + (1 << STATIC_BITS);

#[derive(
    Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, BorshSerialize, BorshDeserialize,
)]
pub struct TypeTag(i64);

impl TypeTag {
    #[must_use]
    #[expect(clippy::cast_possible_wrap, reason = "bounded by STATIC_BITS above")]
    pub const fn of_static_index(index: usize) -> Self {
        let index = index as u64;
        assert!(
            index < (1u64 << STATIC_BITS),
            "a static image cannot hold 2^47 declarations"
        );
        Self(CLASS_BASE + index as i64)
    }

    #[must_use]
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "non-negative by the range check; within usize by the bound"
    )]
    pub const fn static_index(self) -> Option<usize> {
        if self.0 >= CLASS_BASE && self.0 < DYNAMIC_BASE {
            let index = (self.0 - CLASS_BASE) as u64;
            if index > usize::MAX as u64 {
                None
            } else {
                Some(index as usize)
            }
        } else {
            None
        }
    }

    #[must_use]
    pub fn fresh_dynamic() -> Self {
        use std::sync::atomic::{AtomicI64, Ordering};
        static NEXT: AtomicI64 = AtomicI64::new(DYNAMIC_BASE);
        let tag = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(
            tag >= DYNAMIC_BASE,
            "runtime type tag space exhausted (wrapped past i64)",
        );
        Self(tag)
    }

    #[must_use]
    pub const fn as_i64(self) -> i64 {
        self.0
    }

    #[must_use]
    pub const fn from_i64(tag: i64) -> Self {
        Self(tag)
    }

    #[must_use]
    pub const fn is_head(self) -> bool {
        self.0 >= CLASS_BASE
    }

    #[must_use]
    pub const fn is_dynamic(self) -> bool {
        self.0 >= DYNAMIC_BASE
    }
}

impl std::fmt::Display for TypeTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}
