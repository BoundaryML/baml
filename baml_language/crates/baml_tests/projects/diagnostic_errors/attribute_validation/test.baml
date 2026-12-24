// Test HIR validation for duplicate attributes

class HasDuplicateDescription {
  name string
  @@sap.Description(text = "First description")
  @@sap.Alias(name = "AKA")
  @@sap.Description(text = "Second description")
}

class HasDuplicateField {
  name string
  age int
  name int
}

class HasDuplicateFieldAttr {
  name string @sap.Alias(name = "n") @sap.Description(text = "Name") @sap.Alias(name = "nm")
}

enum HasDuplicateVariant {
  RED
  BLUE
  RED
}

enum HasDuplicateEnumAttr {
  ONE
  TWO
  @@sap.Description(text = "First")
  @@sap.Description(text = "Second")
}

enum HasDuplicateVariantAttr {
  ACTIVE @sap.Alias(name = "a") @sap.Alias(name = "active")
  INACTIVE
}
