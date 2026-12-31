class Account {
  balance: int
  function fee(self) -> int {
    return self.balance / 100
  }
  function net(self) -> int {
    return self.balance - self.fee()
  }
}
function main() -> int {
  own acc = 0;
  for (own i = 0; i < 100000; i += 1) {
    own a = Account { balance: i };
    acc += a.net();
  };
  return acc;
}
