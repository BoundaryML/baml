function pieces() -> string[] {
  ["", "a", "é", "日", "😀", "ab", "a😀b", "\u{0}", "\n", "\"", "\\", "abcdefghijklmnopqrstuvwxyz012", "abcdefghijklmnopqrstuvwxyz0123", "abcdefghijklmnopqrstuvwxyz01", "日本語日本語日本語日本", "😀😀😀😀😀😀😀", "😀😀😀😀😀😀😀😀"]
}

function describe(s: string) -> string {
  let at0 = s.at(0) ?? "<null>";
  let atm1 = s.at(-1) ?? "<null>";
  let at99 = s.at(99) ?? "<null>";
  let cps = s.to_code_points();
  `len=${s.length()} bytes=${s.byte_length()} chars=${s.char_count()} at0=${at0} atm1=${atm1} at99=${at99} cps=${cps.length()} up=${s.to_upper_case()} json=${baml.json.stringify(s)} rep=${s.repeat(3).length()} empty=${s.is_empty()}`
}

function slices(s: string) -> string {
  let out = "";
  let n = s.length();
  let i = -2;
  while (i <= n + 2) {
    let j = -2;
    while (j <= n + 2) {
      out = out + "[" + s.slice(i, j) + "]";
      j += 1;
    }
    i += 1;
  }
  out
}

function strings() -> string {
  let ps = pieces();
  let out = "";
  for (let p in ps) {
    out = out + describe(p) + "\n";
    if (p.length() < 10) {
      out = out + slices(p) + "\n";
    }
  }
  // concat growth across the inline limit
  let acc = "";
  let k = 0;
  while (k < 70) {
    acc = acc + "x";
    if (k % 2 == 0) { acc = acc + "é"; }
    out = out + `${acc.length()}:${acc.byte_length()}:${acc == acc + ""}:${acc < acc + "a"} `;
    k += 1;
  }
  out = out + "\n";
  // comparisons among all pieces
  for (let a in ps) {
    let row = "";
    for (let b in ps) {
      let c = if (a < b) { "<" } else { if (a == b) { "=" } else { ">" } };
      row = row + c;
    }
    out = out + row + "\n";
  }
  // map keyed by strings that straddle the inline limit
  let m: map<string, int> = {};
  let idx = 0;
  for (let a in ps) {
    for (let b in ps) {
      m[a + b] = idx;
      idx += 1;
    }
  }
  out = out + `mapsize=${m.length()}\n`;
  for (let a in ps) {
    out = out + `${m[a + a]} `;
  }
  out = out + "\n";
  let keys = m.keys().collect();
  out = out + `first=${baml.json.stringify(keys[0])} last=${baml.json.stringify(keys[keys.length() - 1])}\n`;
  // index_of, split, replace, trim
  let hay = "  😀a😀b日本😀  ";
  out = out + `${hay.index_of("😀") ?? -1} ${hay.last_index_of("😀") ?? -1} ${hay.trim()} ${hay.replace("😀", "<>")} ${hay.replace_all("😀", "")} ${hay.split("😀").length()}\n`;
  let joined = ps.join("|");
  out = out + joined + "\n";
  out = out + string.from_code_points([128512, 97, 26085, 0, 233]) + "\n";
  out
}
