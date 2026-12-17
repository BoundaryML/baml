use std::fmt::Write;

fn report(class: &str, revision: Option<&str>) -> String {
    let mut lines = vec![];
    let title = match revision {
        None => class.to_string(),
        Some(hash) => format!("{class} (rev {hash})"),
    };
    lines.push(title);
    lines.push(format!("{1}/{0}/{1}", class, "end".to_string()));
    let mut out = String::new();
    writeln!(out, "{}", lines.join("\n")).unwrap();
    writeln!(out).unwrap();
    out
}

#[test]
fn with_revision() {
    assert_eq!(report("app", Some("abc")), "app (rev abc)\nend/app/end\n\n");
}

#[test]
fn without_revision() {
    assert_eq!(report("app", None), "app\nend/app/end\n\n");
}
