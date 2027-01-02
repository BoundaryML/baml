// New-style expression-body test
test "new style" {
  own result = "hello"
  assert.not_null(result)
}
