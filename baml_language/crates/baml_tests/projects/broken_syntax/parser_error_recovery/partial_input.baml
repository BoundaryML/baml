// Test parser recovery with partial/incomplete input
class Partial {
  field1: str  // Incomplete type name
  field2  // Missing type entirely
  @  // Incomplete attribute
  field3: string
  @alias(  // Unclosed attribute
  field4: string  // This should break as `field4` is treated as part of the attribute
  field5: string
}

function Incomplete(  // Missing parameters closing
  param1: string

function NextFunction() -> string {  // Should still parse this
  return "parsed"
}

enum  // Missing enum name
  VALUE1
  VALUE2
}

enum ValidEnum {  // Should parse this
  OPTION1
  OPTION2
}
