// Invalid numeric literals: every case must produce E0152 from
// baml_base::num_lit validation, except the one in-range literal kept next to
// the too-large ones, which must produce nothing. Layout mirrors rustc's
// tests/ui/lexer/lex-bad-numeric-literals.rs.

function bad_literals() -> int {
  // No valid digits after the base prefix.
  own no_digits_hex = 0x;
  own no_digits_octal = 0o;
  own no_digits_binary = 0b;
  own no_digits_underscores = 0b__;

  // Digits invalid for the base: one error per offending digit.
  own bad_binary = 0b123;
  own bad_binary_underscores = 0b10_10301;
  own bad_octal = 0o18;
  own bad_octal_underscores = 0o1234_9_5670;

  // Base prefixes are lowercase.
  own upper_hex = 0X1F;
  own upper_binary = 0B10;
  own upper_octal = 0O7;

  // Magnitude exceeds i64::MAX (this used to silently lower to 0).
  own too_large_decimal = 9223372036854775808;
  own too_large_decimal_wide = 99999999999999999999;
  own too_large_hex = 0x8000_0000_0000_0000;
  own too_large_binary = 0b11111111111111111111111111111111111111111111111111111111111111111;
  own too_large_octal = 0o2_000_000_000_000_000_000_000;

  // `int.max_value()` itself fits.
  own at_int_max = 0x7FFF_FFFF_FFFF_FFFF;

  // Bigint literals validate the same way.
  own bigint_no_digits = 0xn;
  own bigint_bad_digit = 0b2n;

  0
}

// Type-level literals go through the same validation.
type BadHexFlag = 0X1F | 0b12
