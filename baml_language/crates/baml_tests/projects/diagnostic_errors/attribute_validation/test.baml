// Test HIR validation for duplicate attributes

class HasDuplicateDescription {
  name string
  @@sap.Description("First description")
  @@sap.Alias("AKA")
  @@sap.Description("Second description")
}

class HasDuplicateField {
  name string
  age int
  name int
}

class HasDuplicateFieldAttr {
  name string @sap.Alias("n") @sap.Description("Name") @sap.Alias("nm")
}

enum HasDuplicateVariant {
  RED
  BLUE
  RED
}

enum HasDuplicateEnumAttr {
  ONE
  TWO
  @@sap.Description("First")
  @@sap.Description("Second")
}

enum HasDuplicateVariantAttr {
  ACTIVE @sap.Alias("a") @sap.Alias("active")
  INACTIVE
}
