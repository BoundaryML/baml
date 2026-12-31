class borrow {
  borrow: borrow
  mut: int
  own: int
  last: once
  lends: int
  drop: int, lend: int, binding_lifetime: int
}

type Callback = (mut: int, own?: int) -> void
type Words = mut | own | once | lends

function lent() -> lends { lends }

function names(mut: int, own: int, last: int, borrow: A) -> B {
  own + 1;
  borrow + borrow * borrow.x + borrow(1);
  borrow = 2;
  borrow[0] == borrow;
  mut + own * mut;
  mut(1);
  once(1);
  last(self);
  drop(x);
  drop = drop + 1;
  file.drop();
  lend[0];
  lend(1) + lend;
  binding_lifetime(x).level;
  own bits = a | mut;
  own named = C { own: own, mut: mut };
  own listed = [mut, own, drop, lend];
  own chosen = f(mut, own, last = borrow, mut = mut);
  borrow mut = c;
  borrow mut mut = c;
  match (c) { borrow => 1, borrow[] => 2, mut => 3, mut[] => 4 }
  if (borrow == 1) { lend } else { drop }
  borrow as B
}
