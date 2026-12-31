/// The most that may be done with a name on one line.
enum BindingLevel {
    /// It may be given away.
    Owns,
    /// It may be changed.
    BorrowMut,
    /// It may be looked at.
    Borrows,
    /// Nothing, until a borrow of it ends.
    Blocked,
    /// Nothing: it was given away or dropped.
    DoesNotExist,
}

/// What `binding_lifetime x` says about `x` on the line that asks.
class BindingLifetime {
    level: root.BindingLevel,
    /// The places `x` borrows from, as written: `["cart.items"]`.
    depends_on: string[],
    /// What is in the way, when something is.
    reason: string?,
}
