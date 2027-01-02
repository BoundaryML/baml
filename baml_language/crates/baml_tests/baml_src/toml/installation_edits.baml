// Editing a toolchain selector in a project file: renaming a key and setting
// its new value keeps the file's comments and unrelated entries, in a standard
// table and in an inline table.

function install_edit_standard_selector() -> string {
    own doc = baml.toml.Table.parse("# project\nname = \"app\"\n[toolchain] # selection\nversion = \"old\" # keep this\nextra = true\n");
    {
        borrow mut toolchain = doc.table("toolchain");
        toolchain.rename("version", "path");
        toolchain.set("path", "./cli");
    }
    doc.to_string()
}

test "install_selector_edit_keeps_leading_comment" {
    assert.contains(install_edit_standard_selector(), "# project")
}

test "install_selector_edit_keeps_table_header_comment" {
    assert.contains(install_edit_standard_selector(), "[toolchain] # selection")
}

test "install_selector_edit_moves_value_comment_to_renamed_key" {
    assert.contains(install_edit_standard_selector(), "path = \"./cli\" # keep this")
}

test "install_selector_edit_keeps_sibling_entry" {
    assert.contains(install_edit_standard_selector(), "extra = true")
}

test "install_selector_edit_drops_old_key" {
    assert.is_true(!install_edit_standard_selector().includes("version ="))
}

function install_edit_inline_selector() -> string {
    own doc = baml.toml.Table.parse("toolchain = { version = \"old\", extra = true } # inline\n");
    {
        borrow mut toolchain = doc.table("toolchain");
        toolchain.rename("version", "channel");
        toolchain.set("channel", "canary");
    }
    doc.to_string()
}

test "install_inline_selector_edit_stays_inline" {
    assert.contains(install_edit_inline_selector(), "toolchain = {")
}

test "install_inline_selector_edit_keeps_comment" {
    assert.contains(install_edit_inline_selector(), "# inline")
}

test "install_inline_selector_edit_keeps_sibling_entry" {
    assert.contains(install_edit_inline_selector(), "extra = true")
}

test "install_inline_selector_edit_sets_renamed_key" {
    assert.equal(baml.toml.Table.parse(install_edit_inline_selector()).table("toolchain").get("channel"), "canary")
}
