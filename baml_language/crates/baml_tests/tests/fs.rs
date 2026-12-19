use baml_tests::baml_test;
#[cfg(unix)]
use bex_external_types::BexExternalValue;
use indexmap::{IndexMap, indexmap};

fn tmp(files: IndexMap<&str, &str>) -> (tempfile::TempDir, String) {
    let tmp = tempfile::TempDir::new().unwrap();
    for (name, contents) in files {
        std::fs::write(tmp.path().join(name), contents).unwrap();
    }
    let root = tmp.path().display().to_string().replace('\\', "/");
    (tmp, root)
}
#[cfg(unix)]
#[tokio::test]
async fn fs_remove_on_symlink_to_dir_removes_link() {
    let (_tmp, root) = tmp(indexmap! {});
    std::fs::create_dir(format!("{root}/real_dir")).unwrap();
    std::fs::write(format!("{root}/real_dir/keep.txt"), "x").unwrap();
    std::os::unix::fs::symlink(format!("{root}/real_dir"), format!("{root}/link")).unwrap();

    let output = baml_test!(&format!(
        r#"
            function main() -> null {{
                baml.fs.remove("{root}/link")
            }}
        "#
    ));

    assert!(output.result.is_ok(), "got: {:?}", output.result);
    assert!(!std::path::Path::new(&format!("{root}/link")).exists());
    assert!(std::path::Path::new(&format!("{root}/real_dir/keep.txt")).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn fs_read_dir_reports_symlink_flag() {
    let (_tmp, root) = tmp(indexmap! { "target.txt" => "content" });
    std::os::unix::fs::symlink(format!("{root}/target.txt"), format!("{root}/link.txt")).unwrap();

    let output = baml_test!(&format!(
        r#"
            function main() -> baml.fs.DirEntry[] {{
                baml.fs.read_dir("{root}")
            }}
        "#
    ));

    let Ok(BexExternalValue::Array { items, .. }) = &output.result else {
        panic!("expected array, got: {:?}", output.result);
    };
    let link = items
        .iter()
        .find_map(|item| {
            let BexExternalValue::Instance { fields, .. } = item else {
                return None;
            };
            match &fields["name"] {
                BexExternalValue::String(name) if name == "link.txt" => Some(fields),
                _ => None,
            }
        })
        .expect("expected link.txt entry");

    assert_eq!(link["is_symlink"], BexExternalValue::Bool(true));
}

#[cfg(unix)]
#[tokio::test]
async fn fs_chmod_sets_the_exact_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_tmp, root) = tmp(indexmap! { "file.txt" => "content" });
    let path = format!("{root}/file.txt");

    let output = baml_test!(&format!(
        r#"
            function main() -> null {{
                baml.fs.chmod("{path}", 0o600);
                baml.fs.chmod("{path}", 0o644);
                null
            }}
        "#
    ));

    assert!(output.result.is_ok(), "got: {:?}", output.result);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o644, "mode was {mode:#o}");
}

#[cfg(unix)]
#[tokio::test]
async fn fs_make_temp_dir_is_private() {
    use std::os::unix::fs::PermissionsExt as _;

    let output = baml_test!(
        r#"
            function main() -> string {
                baml.fs.make_temp_dir("baml_fs_private_")
            }
        "#
    );

    let Ok(BexExternalValue::String(path)) = output.result else {
        panic!("expected a path, got {:?}", output.result);
    };
    let path = path.to_string();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(mode & 0o7777, 0o700, "mode was {mode:#o}");
}

#[cfg(unix)]
#[tokio::test]
async fn fs_chmod_rejects_out_of_range_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_tmp, root) = tmp(indexmap! { "file.txt" => "content" });
    let path = format!("{root}/file.txt");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let output = baml_test!(&format!(
        r#"
            function main() -> string {{
                {{
                    baml.fs.chmod("{path}", 0o100644);
                    "no error thrown"
                }} catch (e) {{
                    baml.errors.InvalidArgument => e.message
                }}
            }}
        "#
    ));

    let Ok(BexExternalValue::String(message)) = &output.result else {
        panic!("expected string, got: {:?}", output.result);
    };
    assert!(
        message.contains("0o100644"),
        "message should name the rejected mode, got: {message}"
    );
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o600, "mode was {mode:#o}");
}

#[cfg(unix)]
#[tokio::test]
async fn fs_symlink_creates_a_link_to_the_target() {
    let (_tmp, root) = tmp(indexmap! { "target.txt" => "content" });

    let output = baml_test!(&format!(
        r#"
            function main() -> string {{
                baml.fs.symlink("{root}/target.txt", "{root}/link.txt");
                baml.fs.read("{root}/link.txt")
            }}
        "#
    ));

    assert_eq!(
        output.result,
        Ok(BexExternalValue::String("content".to_string().into()))
    );
    let link = format!("{root}/link.txt");
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        std::path::Path::new(&format!("{root}/target.txt"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fs_symlink_stores_a_relative_target_verbatim() {
    let (_tmp, root) = tmp(indexmap! { "target.txt" => "content" });

    let output = baml_test!(&format!(
        r#"
            function main() -> string {{
                baml.fs.symlink("target.txt", "{root}/link.txt");
                baml.fs.read("{root}/link.txt")
            }}
        "#
    ));

    assert_eq!(
        output.result,
        Ok(BexExternalValue::String("content".to_string().into()))
    );
    assert_eq!(
        std::fs::read_link(format!("{root}/link.txt")).unwrap(),
        std::path::Path::new("target.txt")
    );
}
