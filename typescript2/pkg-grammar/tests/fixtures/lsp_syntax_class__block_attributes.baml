class TestClassAlias {
  @alias("key-dash")
  @description(#"
     This is a description for key
     af asdf
   "#)
  key string
  @alias("key21")
  @alias("key22")
  key2 string
  @alias("key with space")
  key3 string
  @alias("key.with.punctuation/123")
  key4 string
}

@description("A test")
@alias("AKAHasTwo")
class HasTwoBlockAttributes {
  name string
}

@description("A test")
@alias("AKAHasTwo")
@description("A second description")
class HasThreeBlockAttributes {
  name string
}

// error: Attribute "@description" can only be defined once.
//   -->  class/attributes.baml:20
//    |
// 19 |   name string
// 20 |   @@description("A test")
//    |
// error: Attribute "@description" can only be defined once.
//   -->  class/attributes.baml:22
//    |
// 21 |   @@alias("AKAHasTwo")
// 22 |   @@description("A second description")
//    |
// error: Attribute "@description" can only be defined once.
//   -->  class/attributes.baml:20
//    |
// 19 |   name string
// 20 |   @@description("A test")
//    |
