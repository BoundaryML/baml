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

#[test]
fn widths_and_precisions() {
    let (n, name, x) = (42u32, "ab", 1.0f64 / 3.0);
    assert_eq!(format!("[{:5}][{:<5}][{:^5}][{:05}]", n, n, n, n), "[   42][42   ][ 42  ][00042]");
    assert_eq!(format!("[{:5}][{:>5}][{:*^6}]", name, name, name), "[ab   ][   ab][**ab**]");
    assert_eq!(format!("{:.3} {:8.2}|{:08.2}", x, x, -x), "0.333     0.33|-0000.33");
    assert_eq!(format!("{:.1} {:.0} {:.0}", 0.25f64, 2.5f64, 1e15f64), "0.2 2 1000000000000000");
    assert_eq!(format!("{:.2}", f64::INFINITY), "inf");
    assert_eq!(format!("{:.1}", "\u{e9}x"), "\u{e9}");
    assert_eq!(format!("{:03}", -5i32), "-05");
}

#[test]
fn hexadecimal() {
    let (b, n) = (10u8, 48879u64);
    assert_eq!(format!("\\x{:02x} {:X} {:#x} {:#06x}", b, n, n, b), "\\x0a BEEF 0xbeef 0x000a");
    assert_eq!(format!("{:x}", u64::MAX), "ffffffffffffffff");
}

#[test]
fn seconds() {
    let d = std::time::Duration::from_millis(1500);
    assert_eq!(format!("{:0.6}s", d.as_secs_f64()), "1.500000s");
    assert_eq!((d.subsec_nanos(), d.subsec_millis()), (500_000_000, 500));
}
