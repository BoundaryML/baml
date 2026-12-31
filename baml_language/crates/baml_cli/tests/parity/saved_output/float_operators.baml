function vals() -> float[] {
  [0.0, -0.0, 1.0, -1.0, 0.1, 0.30000000000000004, 2.5, -2.5, 1e300, 5e-324, 1e21, 1e-7, float.nan(), float.inf(), -float.inf(), 9223372036854775807.0, -9223372036854775808.0, 3.0]
}

function op0(a: float, b: float) -> string {
  `${a + b}`
}

function op1(a: float, b: float) -> string {
  `${a - b}`
}

function op2(a: float, b: float) -> string {
  `${a * b}`
}

function op3(a: float, b: float) -> string {
  `${a / b}`
}

function op4(a: float, b: float) -> string {
  `${a % b}`
}

function op5(a: float, b: float) -> string {
  `${a == b}`
}

function op6(a: float, b: float) -> string {
  `${a != b}`
}

function op7(a: float, b: float) -> string {
  `${a < b}`
}

function op8(a: float, b: float) -> string {
  `${a <= b}`
}

function op9(a: float, b: float) -> string {
  `${a > b}`
}

function op10(a: float, b: float) -> string {
  `${a >= b}`
}

function float_operators() -> string {
  let vs = vals();
  let out = "";
  for (let a in vs) { out = out + `v ${a} floor ${a.floor()} ceil ${a.ceil()} trunc ${a.trunc()} round ${a.round()} abs ${a.abs()} neg ${-a} sqrt ${a.sqrt()} nan ${a.is_nan()} fin ${a.is_finite()} json ` + (baml.json.stringify(a) catch_all (e) { _ => "E" }) + "\n"; }
  for (let a in vs) { out = out + "toint " + (`${a.itrunc()}` catch_all (e) { _ => "E" }) + " " + (`${a.iround()}` catch_all (e) { _ => "E" }) + " " + (`${a.ifloor()}` catch_all (e) { _ => "E" }) + "\n"; }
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
  out = out + "op ==\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op5(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op !=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op6(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op <\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op7(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op <=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op8(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op >\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op9(a, b) + " "; } out = out + row + "\n"; }
  out = out + "op >=\n";
  for (let a in vs) { let row = ""; for (let b in vs) { row = row + op10(a, b) + " "; } out = out + row + "\n"; }
  out
}
