//! What a computation notes in the `Cx` besides what it gives: the holes it
//! finds and the support the port then needs. A result that is remembered is
//! given again with what was noted for it, so the `Cx` of each boundary has
//! what it would have had the result been found in it.

use std::collections::BTreeSet;

use crate::cx::{Cx, Support};

#[derive(Default)]
pub(crate) struct Noted {
    holes: BTreeSet<String>,
    support: BTreeSet<Support>,
    explicit_construct: BTreeSet<String>,
}

impl Noted {
    /// Runs `f`, and gives what it notes in `cx` with what it gives.
    pub(crate) fn of<T>(cx: &Cx, f: impl FnOnce() -> T) -> (T, Option<Box<Noted>>) {
        let holes = cx.holes.take();
        let support = cx.support.take();
        let explicit_construct = cx.explicit_construct.take();
        let found = f();
        let noted = Noted {
            holes: cx.holes.replace(holes),
            support: cx.support.replace(support),
            explicit_construct: cx.explicit_construct.replace(explicit_construct),
        };
        noted.again(cx);
        let nothing = noted.holes.is_empty()
            && noted.support.is_empty()
            && noted.explicit_construct.is_empty();
        (found, (!nothing).then(|| Box::new(noted)))
    }

    /// Notes it in `cx` again.
    pub(crate) fn again(&self, cx: &Cx) {
        cx.holes.borrow_mut().extend(self.holes.iter().cloned());
        cx.support.borrow_mut().extend(self.support.iter().copied());
        let mut explicit_construct = cx.explicit_construct.borrow_mut();
        explicit_construct.extend(self.explicit_construct.iter().cloned());
    }
}
