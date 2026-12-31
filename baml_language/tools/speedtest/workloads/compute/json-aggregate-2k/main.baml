class Row {
  account: string
  amount_cents: int | float
  active: bool
}

class Total {
  account: string
  total_cents: int
}

class Invalid {
  message: string
}

function rows_json(n: int) -> string {
  own seed = 11;
  own parts: string[] = [];
  for (own i = 0; i < n; i += 1) {
    seed = seed * 16807 % 2147483647;
    own account = (seed % 97).to_string();
    while (account.length() < 3) { account = "0" + account; }
    own amount = (seed % 100000).to_string();
    if (i % 5 == 0) { amount = amount + ".0"; }
    own active = if (seed % 7 != 0) { "true" } else { "false" };
    parts.push("{\"account\": \"acct-" + account + "\", \"amount_cents\": " + amount + ", \"active\": " + active + "}");
  }
  "[" + parts.join(", ") + "]"
}

function aggregate(raw: string) -> string {
  own rows = baml.json.decode<Row[]>(raw);
  own totals: map<string, int> = {};
  for (own row in rows) {
    if (!row.account.is_ascii()) { throw Invalid { message: "non-ASCII account" }; }
    own amount = match (row.amount_cents) {
      own n: int => n,
      own f: float => {
        if (f != f.floor() || f < 0.0 || f > 1000000.0) {
          throw Invalid { message: "invalid amount" };
        }
        f.itrunc()
      }
    };
    if (amount < 0 || amount > 1000000) { throw Invalid { message: "invalid amount" }; }
    if (row.active) { totals[row.account] = (totals.get(row.account) ?? 0) + amount; }
  }
  own accounts = totals.keys();
  accounts.sort();
  own output: Total[] = [];
  for (own account in accounts) {
    output.push(Total { account: account, total_cents: totals.get(account) ?? 0 });
  }
  baml.json.stringify(output)
}

function main() -> int {
  own raw = rows_json(2048);
  own check = 0;
  for (own i = 0; i < 20; i += 1) {
    own out = aggregate(raw) catch (_) { own _ => "invalid" };
    own h = 0;
    for (own c in out.to_code_points()) { h = (h * 31 + c) % 1000000007; }
    check = (check + h + out.length()) % 1000000007;
  }
  check
}
