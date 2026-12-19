mod common;

use bex_engine::BexExternalValue;
use common::{EngineProgram, assert_engine_executes};

#[tokio::test]
async fn backtick_crlf_normalization() -> anyhow::Result<()> {
    assert_engine_executes(EngineProgram {
        source: "function main() -> string {\n    `line1\r\nline2`\n}\n",
        entry: "main",
        expected: Ok(BexExternalValue::String("line1\nline2".into())),
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn backtick_lone_cr_normalization() -> anyhow::Result<()> {
    assert_engine_executes(EngineProgram {
        source: "function main() -> string {\n    `line1\rline2`\n}\n",
        entry: "main",
        expected: Ok(BexExternalValue::String("line1\nline2".into())),
        ..Default::default()
    })
    .await
}

#[tokio::test]
async fn backtick_m3_ws_trailing_spaces_after_tag_alone() -> anyhow::Result<()> {
    assert_engine_executes(EngineProgram {
        source: "
            function main() -> string {
                let xs = [\"a\", \"b\"]
                `
${for (let n in xs)}   \n${n}
${endfor}
end`
            }
        ",
        entry: "main",
        expected: Ok(BexExternalValue::String("a\nb\nend".into())),
        ..Default::default()
    })
    .await
}
