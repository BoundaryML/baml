// Valid numeric literals in every base, with underscore separators; must
// compile without diagnostics.

function good_literals() -> int {
  own hex = 0xFF;
  own hex_lower = 0xcafe;
  own octal = 0o755;
  own binary = 0b1010;
  own plain_zero_prefixed = 0x0;
  own underscores = 1_000_000;
  own trailing_underscore = 1_;
  own hex_underscores = 0xFF_FF;
  own underscore_after_prefix = 0x_F;
  own int_max = 0x7FFF_FFFF_FFFF_FFFF;
  own negative = -0xFF;
  own big_hex = 0xFFFF_FFFF_FFFF_FFFF_FFFFn;
  own big_underscores = 1_000n;
  own float_mantissa = 1_000.5;
  own float_exponent = 1e1_0;
  hex + octal + binary
}

// Literal types accept the new bases.
type ReadFlag = 0x1
type Permissions = 0o644 | 0o755
type Mask = 0b1111 | 0b0000
