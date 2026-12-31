class FieldAttributes {
    // Description attribute
    @sap.Description(text = "In USD")
    money: int
    // Alias attribute
    @sap.Alias(name = "currency_code")
    currency: string
    // Skip attribute
    @sap.Skip
    name: string
    // Stream done attribute
    @sap.stream.Done
    summary: string
    // Stream not null attribute
    @stream.not_null
    details: string?
    // Stream with state attribute
    @stream.with_state
    state: string

    // Multiple attributes
    @sap.Description(text = "Multiple attributes")
    @sap.Alias(name = "multiple_alias")
    @sap.stream.Done
    @stream.not_null
    multiple: string?
}

class ClassAttributes {
    name: string
}
