// Test index access expressions

class IndexUser {
  name: string
  age: int
  tags: string[]
}

function IndexAccess(users: IndexUser[]) -> string {
  // Array indexing with literal
  borrow first = users[0];

  // Array indexing with variable
  own idx = 1;
  borrow second = users[idx];

  // Nested: array element field access
  own firstName = users[0].name;

  // Deeply nested: array then field then index
  own tag = users[0].tags[0];

  return firstName;
}
