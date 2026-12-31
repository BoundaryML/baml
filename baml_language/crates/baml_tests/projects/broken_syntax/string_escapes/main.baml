// An escape sequence that does not decode is reported once, where the
// literal is read. In an expression the message offers a raw string as the
// fix; in a type, a pattern or an attribute argument it does not, since a raw
// string would not parse there. Byte strings and backtick text have escape
// rules of their own, and a raw string has no escapes at all.

@alias("con\gig")
class Config {
  @alias("mo\de")
  mode: "fa\st" | "slow"
}

enum Level {
  @alias("lo\w")
  Low
}

type Mode = "fa\st";

function literal_type(x: "a\d") -> int { 1 }

function patterns(x: string) -> int {
  match (x) {
    "fa\st" => 1,
    _ => 2,
  }
}

function expressions(x: string) -> string {
  own s = "bad\d";
  own b = b"\u{41}é\x80";
  own t = `one\q${x}two\z${for (own y in [x])}in\xZZ ${y}${endfor}${"\d"}`;
  own r = r"\d";
  own o = { "ke\y": 1 };
  s
}

test "na\me" {
  own _unused = 1;
}
