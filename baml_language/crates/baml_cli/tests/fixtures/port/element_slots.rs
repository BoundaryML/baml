fn extend(range: &mut (char, char), end: char) -> Result<(), String> {
    if end < range.0 {
        return Err(format!("invalid range {}-{}", range.0, end));
    }
    range.1 = end;
    Ok(())
}

fn ranges(spec: &str) -> Result<Vec<(char, char)>, String> {
    let mut out: Vec<(char, char)> = Vec::new();
    let mut dash = false;
    for c in spec.chars() {
        if c == '-' {
            dash = true;
        } else if dash {
            let r = out.last_mut().unwrap();
            extend(r, c)?;
            dash = false;
        } else {
            out.push((c, c));
            extend(out.last_mut().unwrap(), c)?;
        }
    }
    Ok(out)
}

pub fn summary(spec: &str) -> String {
    match ranges(spec) {
        Ok(rs) => {
            let mut s = String::new();
            for r in rs {
                s.push(r.0);
                s.push(r.1);
            }
            s
        }
        Err(e) => e,
    }
}

#[test]
fn widens_last_range() {
    assert_eq!(summary("a-cxy-z"), "acxxyz".to_string());
    assert_eq!(summary("c-a"), "invalid range c-a".to_string());
}
