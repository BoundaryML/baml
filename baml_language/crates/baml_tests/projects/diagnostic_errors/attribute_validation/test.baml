// Test HIR validation for duplicate attributes

@sap.Description(text = "First description")
@sap.Alias(name = "AKA")
@sap.Description(text = "Second description")
class HasDuplicateDescription {
  name: string
}

class HasDuplicateField {
  name: string
  age: int
  name: int
}

class HasDuplicateFieldAttr {
  @sap.Alias(name = "n")
  @sap.Description(text = "Name")
  @sap.Alias(name = "nm")
  name: string
}

enum HasDuplicateVariant {
  RED
  BLUE
  RED
}

@sap.Description(text = "First")
@sap.Description(text = "Second")
enum HasDuplicateEnumAttr {
  ONE
  TWO
}

enum HasDuplicateVariantAttr {
  @sap.Alias(name = "a")
  @sap.Alias(name = "active")
  ACTIVE
  INACTIVE
}
