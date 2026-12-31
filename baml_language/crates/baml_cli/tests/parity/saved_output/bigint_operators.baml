function bvals() -> bigint[] {
  [0n, 1n, -1n, 2n, 7n, -7n, 9223372036854775807n, -9223372036854775808n, 9223372036854775808n, -9223372036854775809n, 18446744073709551616n, 4611686018427387904n, -4611686018427387904n, 4611686018427387903n, -4611686018427387905n, 340282366920938463463374607431768211456n, -340282366920938463463374607431768211455n, 63n, 64n, 65n, 128n]
}

function b0(a: bigint, b: bigint) -> string { `${a + b}` }
function b1(a: bigint, b: bigint) -> string { `${a - b}` }
function b2(a: bigint, b: bigint) -> string { `${a * b}` }
function b3(a: bigint, b: bigint) -> string { `${a / b}` catch_all_panics (e) { _ => "P" } }
function b4(a: bigint, b: bigint) -> string { `${a % b}` catch_all_panics (e) { _ => "P" } }
function b5(a: bigint, b: bigint) -> string { `${a & b}` }
function b6(a: bigint, b: bigint) -> string { `${a | b}` }
function b7(a: bigint, b: bigint) -> string { `${a ^ b}` }
function b8(a: bigint, b: bigint) -> string { if (b > 200n) { "S" } else { `${a << b}` catch_all_panics (e) { _ => "P" } } }
function b9(a: bigint, b: bigint) -> string { `${a >> b}` catch_all_panics (e) { _ => "P" } }
function cmp(a: bigint, b: bigint) -> string { `${a < b}${a <= b}${a == b}${a != b}${a > b}${a >= b}` }

function mixed(a: bigint, i: int) -> string {
  let x: bigint = a;
  x += i;
  let y: bigint = a;
  y *= i;
  `${x},${y}`
}

function bigint_operators() -> string {
  let vs = bvals();
  let out = "";
  for (let a in vs) {
    out = out + `${a} neg=${-a} json=${baml.json.stringify(a)} toint=` + (`${a.to_int()}` catch_all (e) { _ => "E" }) + "\n";
    for (let b in vs) {
      out = out + b0(a, b) + " " + b1(a, b) + " " + b2(a, b) + " " + b3(a, b) + " " + b4(a, b) + " " + b5(a, b) + " " + b6(a, b) + " " + b7(a, b) + " " + b8(a, b) + " " + b9(a, b) + " " + cmp(a, b) + "\n";
    }
    for (let i in [0, 1, -1, 9223372036854775807, -9223372036854775807 - 1]) {
      out = out + mixed(a, i) + ";";
    }
    out = out + "\n";
  }
  let m: map<bigint, int> = {};
  let idx = 0;
  for (let a in vs) { m[a] = idx; m[a * 1n] = idx + 100; idx += 1; }
  out = out + `${m.length()} ${m[9223372036854775808n]} ${m[0n]}\n`;
  out
}
