test "with quorum" with testing.Quorum(5, 3) {
  own result = "hello"
  assert.not_null(result)
}
