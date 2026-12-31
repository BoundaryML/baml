test "simple test" {
  own x = 1 + 2
  assert.equal(x, 3)
}

test "with not_null" {
  own result = "hello"
  assert.not_null(result)
}
