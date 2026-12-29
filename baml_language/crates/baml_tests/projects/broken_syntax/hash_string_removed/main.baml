class Record {
    @description(#"legacy description"#)
    value: string
}

function hash_strings() -> string {
    let scalar = #"value"#;
    let values = {
        #"key"#: ##"nested \"# delimiter"##,
    };
    `${scalar}: ${values.length()}`
}
