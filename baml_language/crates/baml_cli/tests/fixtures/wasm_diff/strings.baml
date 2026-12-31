function pieces() -> string[] {
  ["", "a", "é", "日", "😀", "ab", "a😀b", "\u{0}", "\n", "\"", "\\", "abcdefghijklmnopqrstuvwxyz012", "abcdefghijklmnopqrstuvwxyz0123", "abcdefghijklmnopqrstuvwxyz01", "日本語日本語日本語日本", "😀😀😀😀😀😀😀", "😀😀😀😀😀😀😀😀"]
}

function describe(s: string) -> string {
  own at0 = s.at(0) ?? "<null>";
  own atm1 = s.at(-1) ?? "<null>";
  own at99 = s.at(99) ?? "<null>";
  own cps = s.to_code_points();
  `len=${s.length()} bytes=${s.byte_length()} chars=${s.char_count()} at0=${at0} atm1=${atm1} at99=${at99} cps=${cps.length()} up=${s.to_upper_case()} json=${baml.json.stringify(s)} rep=${s.repeat(3).length()} empty=${s.is_empty()}`
}

function slices(s: string) -> string {
  own out = "";
  own n = s.length();
  own i = -2;
  while (i <= n + 2) {
    own j = -2;
    while (j <= n + 2) {
      out = out + "[" + s.slice(i, j) + "]";
      j += 1;
    }
    i += 1;
  }
  out
}

function main() -> string {
  own ps = pieces();
  own out = "";
  for (own p in ps) {
    out = out + describe(p) + "\n";
    if (p.length() < 10) {
      out = out + slices(p) + "\n";
    }
  }
  // concat growth across the inline limit
  own acc = "";
  own k = 0;
  while (k < 70) {
    acc = acc + "x";
    if (k % 2 == 0) { acc = acc + "é"; }
    out = out + `${acc.length()}:${acc.byte_length()}:${acc == acc + ""}:${acc < acc + "a"} `;
    k += 1;
  }
  out = out + "\n";
  // comparisons among all pieces
  for (own a in ps) {
    own row = "";
    for (own b in ps) {
      own c = if (a < b) { "<" } else { if (a == b) { "=" } else { ">" } };
      row = row + c;
    }
    out = out + row + "\n";
  }
  // map keyed by strings that straddle the inline limit
  own m: map<string, int> = {};
  own idx = 0;
  for (own a in ps) {
    for (own b in ps) {
      m[a + b] = idx;
      idx += 1;
    }
  }
  out = out + `mapsize=${m.length()}\n`;
  for (own a in ps) {
    out = out + `${m[a + a]} `;
  }
  out = out + "\n";
  own keys = m.keys().collect();
  out = out + `first=${baml.json.stringify(keys[0])} last=${baml.json.stringify(keys[keys.length() - 1])}\n`;
  // index_of, split, replace, trim
  own hay = "  😀a😀b日本😀  ";
  out = out + `${hay.index_of("😀") ?? -1} ${hay.last_index_of("😀") ?? -1} ${hay.trim()} ${hay.replace("😀", "<>")} ${hay.replace_all("😀", "")} ${hay.split("😀").length()}\n`;
  own joined = ps.join("|");
  out = out + joined + "\n";
  out = out + string.from_code_points([128512, 97, 26085, 0, 233]) + "\n";
  out
}
