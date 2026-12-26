class FieldAttributes {
    // Description attribute
    money int @sap.Description(text = "In USD")
    // Alias attribute
    currency string @sap.Alias(name = "currency_code")
    // Skip attribute
    name string @sap.Skip
    // Stream done attribute
    summary string @sap.stream.Done
    // Stream not null attribute
    details string? @stream.not_null
    // Stream with state attribute
    state string @stream.with_state

    // Multiple attributes
    multiple string? @sap.Description(text = "Multiple attributes") @sap.Alias(name = "multiple_alias") @sap.stream.Done @stream.not_null
}

class ClassAttributes {
    name string
}
