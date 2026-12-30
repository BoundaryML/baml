function vals() -> int[] {
  [0, 1, -1, 2, -2, 3, 7, -7, 63, 64, 65, -63, -64, 100, 9223372036854775807, int.min_value(), 4611686018427387904, -4611686018427387905, 4294967296, 4294967295, 2147483648, -2147483649]
}

function op0(a: int, b: int) -> string {
  `${a + b}` catch_all_panics (e) { _ => "P" }
}

function op1(a: int, b: int) -> string {
  `${a - b}` catch_all_panics (e) { _ => "P" }
}

function op2(a: int, b: int) -> string {
  `${a * b}` catch_all_panics (e) { _ => "P" }
}

function op3(a: int, b: int) -> string {
  `${a / b}` catch_all_panics (e) { _ => "P" }
}

function op4(a: int, b: int) -> string {
  `${a % b}` catch_all_panics (e) { _ => "P" }
}

function op5(a: int, b: int) -> string {
  `${a & b}` catch_all_panics (e) { _ => "P" }
}

function op6(a: int, b: int) -> string {
  `${a | b}` catch_all_panics (e) { _ => "P" }
}

function op7(a: int, b: int) -> string {
  `${a ^ b}` catch_all_panics (e) { _ => "P" }
}

function op8(a: int, b: int) -> string {
  `${a << b}` catch_all_panics (e) { _ => "P" }
}

function op9(a: int, b: int) -> string {
  `${a >> b}` catch_all_panics (e) { _ => "P" }
}

function op10(a: int, b: int) -> string {
  `${a == b}` catch_all_panics (e) { _ => "P" }
}

function op11(a: int, b: int) -> string {
  `${a != b}` catch_all_panics (e) { _ => "P" }
}

function op12(a: int, b: int) -> string {
  `${a < b}` catch_all_panics (e) { _ => "P" }
}

function op13(a: int, b: int) -> string {
  `${a <= b}` catch_all_panics (e) { _ => "P" }
}

function op14(a: int, b: int) -> string {
  `${a > b}` catch_all_panics (e) { _ => "P" }
}

function op15(a: int, b: int) -> string {
  `${a >= b}` catch_all_panics (e) { _ => "P" }
}

function int_operators() -> string {
  let vs = vals();
  let out = "";
  out = out + "op +\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op0(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op -\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op1(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op *\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op2(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op /\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op3(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op %\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op4(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op &\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op5(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op |\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op6(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op ^\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op7(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op <<\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op8(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op >>\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op9(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op ==\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op10(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op !=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op11(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op <\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op12(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op <=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op13(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op >\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op14(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op >=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op15(a, b) + " "; } out = out + row + "\n"; }
  out = out + "c int.min_value() / -1 = " + ({`${int.min_value() / -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 / 2 = " + ({`${-7 / 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 / -2 = " + ({`${7 / -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 / 63 = " + ({`${1 / 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 / 64 = " + ({`${1 / 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 / 63 = " + ({`${-1 / 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 / 64 = " + ({`${-8 / 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 / 0 = " + ({`${5 / 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c int.min_value() % -1 = " + ({`${int.min_value() % -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 % 2 = " + ({`${-7 % 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 % -2 = " + ({`${7 % -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 % 63 = " + ({`${1 % 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 % 64 = " + ({`${1 % 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 % 63 = " + ({`${-1 % 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 % 64 = " + ({`${-8 % 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 % 0 = " + ({`${5 % 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c int.min_value() << -1 = " + ({`${int.min_value() << -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 << 2 = " + ({`${-7 << 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 << -2 = " + ({`${7 << -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 << 63 = " + ({`${1 << 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 << 64 = " + ({`${1 << 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 << 63 = " + ({`${-1 << 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 << 64 = " + ({`${-8 << 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 << 0 = " + ({`${5 << 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c int.min_value() >> -1 = " + ({`${int.min_value() >> -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 >> 2 = " + ({`${-7 >> 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 >> -2 = " + ({`${7 >> -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 >> 63 = " + ({`${1 >> 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 >> 64 = " + ({`${1 >> 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 >> 63 = " + ({`${-1 >> 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 >> 64 = " + ({`${-8 >> 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 >> 0 = " + ({`${5 >> 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c int.min_value() * -1 = " + ({`${int.min_value() * -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 * 2 = " + ({`${-7 * 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 * -2 = " + ({`${7 * -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 * 63 = " + ({`${1 * 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 * 64 = " + ({`${1 * 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 * 63 = " + ({`${-1 * 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 * 64 = " + ({`${-8 * 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 * 0 = " + ({`${5 * 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c int.min_value() - -1 = " + ({`${int.min_value() - -1}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -7 - 2 = " + ({`${-7 - 2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 7 - -2 = " + ({`${7 - -2}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 - 63 = " + ({`${1 - 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 1 - 64 = " + ({`${1 - 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -1 - 63 = " + ({`${-1 - 63}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c -8 - 64 = " + ({`${-8 - 64}` catch_all_panics (e) { _ => "P" }}) + "\n";
  out = out + "c 5 - 0 = " + ({`${5 - 0}` catch_all_panics (e) { _ => "P" }}) + "\n";
  for (let a in vs) { out = out + `neg ${-a} abs ${a.abs()} ` + "\n"; }
  out
}
