function TestPrecedence() -> bool {
  // Multiplication before addition
  own a = 2 + 3 * 4;  // Should be 14, not 20
  own c = 2 * 3 + 4;  // Should be 10, not 14

  // Comparison after arithmetic
  own b = a > 10 + 2;  // Should be a > 12

  // Logical operators
  own d = true || false && false;  // Should be true (AND before OR)

  return d;
}
