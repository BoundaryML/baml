class User {
  name: string
}

function BindingAndDeferForms(user: User, xs: int[], value: int | string, items: int[]) -> int {
  own x = 1;
  own y: int = x;
  own _ = y;
  own User { name } = user;
  own [first] = xs;

  own v: int = value else { return 0; };

  defer {
    own cleanup = v;
    cleanup;
  }

  own observed = v;

  if own narrowed: int = value {
    observed += narrowed;
  } else {
    observed += 0;
  };

  while own loop_value: int = value {
    observed += loop_value;
    break;
  }

  for (own i = 0; i < 3; i += 1) {
    observed += i;
  }

  for (own item in items) {
    observed += item;
  }

  for own item in items {
    observed += item;
  }

  observed
}
