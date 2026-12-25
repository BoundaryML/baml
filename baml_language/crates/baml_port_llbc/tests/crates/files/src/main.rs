use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// The lines of a file that are not comments, as a list of patterns is read.
fn patterns(path: &Path) -> io::Result<Vec<String>> {
    let file = File::open(path).map_err(|e| {
        io::Error::new(e.kind(), format!("{}: {}", path.display(), e))
    })?;
    patterns_from_reader(file)
}

fn patterns_from_reader<R: Read>(reader: R) -> io::Result<Vec<String>> {
    let mut found = vec![];
    for line in BufReader::new(reader).lines() {
        let line = line?;
        if !line.starts_with('#') {
            found.push(line);
        }
    }
    Ok(found)
}

fn all_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = vec![];
    let n = File::open(path)?.read_to_end(&mut bytes)?;
    assert_eq!(n, bytes.len());
    Ok(bytes)
}

/// Reads in pieces, through the part of the buffer that is free.
fn pieces(path: &Path) -> io::Result<(usize, Vec<u8>)> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 16];
    let mut end = 0;
    let mut reads = 0;
    loop {
        if end == buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
        let n = file.read(&mut buf[end..])?;
        reads += 1;
        if n == 0 {
            break;
        }
        end += n;
    }
    buf.truncate(end);
    Ok((reads, buf))
}

fn halves(path: &Path) -> io::Result<()> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut first = vec![];
    let n = reader.read_until(b'\n', &mut first)?;
    println!("first {n} {}", String::from_utf8_lossy(&first));
    let mut four = [0u8; 4];
    reader.read_exact(&mut four)?;
    println!("four {:?}", four);
    let rest = io::read_to_string(&mut reader)?;
    println!("rest {rest:?}");
    if let Err(e) = reader.read_exact(&mut four) {
        println!("{:?}: {e} {e:?}", e.kind());
    }
    Ok(())
}

fn tree(path: &Path, depth: usize) -> io::Result<()> {
    let mut entries = vec![];
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        entries.push((entry.file_name(), entry.path(), entry.file_type()?));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path, kind) in &entries {
        let what = if kind.is_dir() {
            "dir"
        } else if kind.is_symlink() {
            "link"
        } else {
            "file"
        };
        println!("{depth} {} {what}", name.to_string_lossy());
        if kind.is_dir() {
            tree(path, depth + 1)?;
        }
    }
    Ok(())
}

fn about(path: &Path) -> io::Result<()> {
    let followed = fs::metadata(path)?;
    let itself = fs::symlink_metadata(path)?;
    println!(
        "{} {} {} {}",
        followed.len(),
        followed.is_file(),
        itself.file_type().is_symlink(),
        itself.is_dir(),
    );
    let open = File::open(path)?;
    println!("{:?} {:?}", followed.file_type(), itself.file_type());
    let permissions = followed.permissions();
    println!(
        "{permissions:?} {} {} {}",
        permissions.mode(),
        permissions.mode() & 0o111 != 0,
        permissions.readonly(),
    );
    let text = format!("{followed:?}");
    println!("{}", text.split(", accessed").next().unwrap());
    let again = fs::OpenOptions::new().read(true).write(false).open(path)?;
    println!("{}", again.metadata()?.ino() == followed.ino());
    let missing = fs::OpenOptions::new().read(true).open(path.join("none"));
    println!("{}", missing.is_err());
    println!("{}", open.metadata()?.len() == followed.len());
    let epoch = std::time::SystemTime::UNIX_EPOCH;
    println!("{}", open.metadata()?.modified()? == followed.modified()? && followed.modified()? > epoch);
    Ok(())
}

/// Follows the path in the first line of a file, as `.git` files are: the
/// second file opened is dropped on every way out.
fn pointed_at(data: &Path, name: &str) -> Result<String, Option<String>> {
    let file = match File::open(data.join(name)) {
        Ok(file) => BufReader::new(file),
        Err(e) => return Err(Some(format!("{:?}", e.kind()))),
    };
    let target = match file.lines().next() {
        Some(Ok(line)) => line,
        Some(Err(e)) => return Err(Some(format!("{:?}", e.kind()))),
        None => return Err(None),
    };
    let Some(target) = target.strip_prefix("to: ") else {
        return Err(None);
    };
    let file = match File::open(data.join(target)) {
        Ok(file) => BufReader::new(file),
        Err(_) => return Err(None),
    };
    match file.lines().next() {
        Some(Ok(line)) => Ok(line),
        Some(Err(e)) => Err(Some(format!("{:?}", e.kind()))),
        None => Err(None),
    }
}

/// Writes a file, over what it had and then after it, and reads it back.
fn written(path: &Path) -> io::Result<String> {
    let mut file = File::create(path)?;
    file.write_all(b"first\n")?;
    write!(file, "{} and {}\n", 2, "three")?;
    file.flush()?;
    drop(file);
    let mut more = fs::OpenOptions::new().append(true).open(path)?;
    let n = more.write(b"last")?;
    drop(more);
    if let Err(e) = File::create(path.join("none")) {
        println!("{:?}", e.kind());
    }
    let text = fs::read_to_string(path)?;
    fs::remove_file(path)?;
    Ok(format!("{n} {text:?}"))
}

/// Links, moves and locks a file, and says what each step left.
fn moved(path: &Path) -> io::Result<String> {
    let (link, other, soft) = (
        path.with_extension("link"),
        path.with_extension("other"),
        path.with_extension("soft"),
    );
    fs::write(path, "kept")?;
    fs::hard_link(path, &link)?;
    let again = fs::hard_link(path, &link).map_err(|e| e.kind());
    fs::rename(path, &other)?;
    let gone = fs::metadata(path).is_err();
    std::os::unix::fs::symlink(&other, &soft)?;
    let pointed = fs::symlink_metadata(&soft)?.file_type().is_symlink();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o640))?;
    let mode = fs::metadata(&link)?.permissions().mode() & 0o777;
    let text = fs::read_to_string(&soft)?;
    for made in [&link, &other, &soft] {
        fs::remove_file(made)?;
    }
    let lost = fs::rename(path, &other).map_err(|e| e.kind());
    let temp = !std::env::temp_dir().as_os_str().is_empty();
    Ok(format!("{again:?} {gone} {pointed} {mode} {text} {lost:?} {temp}"))
}

fn show<T>(name: &str, r: io::Result<T>, text: fn(T) -> String) {
    match r {
        Ok(v) => println!("{name}: {}", text(v)),
        Err(e) => println!("{name}: {:?}: {e} {e:?}", e.kind()),
    }
}

fn main() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let list = data.join("patterns.txt");
    show("patterns", patterns(&list), |p| format!("{p:?}"));
    show("crlf", patterns(&data.join("deep/crlf.txt")), |p| format!("{p:?}"));
    show("not utf8", patterns(&data.join("deep/latin1.txt")), |p| format!("{p:?}"));
    show("bytes", all_bytes(&list), |b| b.len().to_string());
    show("pieces", pieces(&list), |(n, b)| format!("{n} {}", b.len()));
    show("halves", halves(&list), |()| "done".into());
    show("tree", tree(&data, 0), |()| "done".into());
    show("about", about(&list), |()| "done".into());
    show("link", about(&data.join("link.txt")), |()| "done".into());
    show("missing", about(&data.join("nothing")), |()| "done".into());
    show("a file", tree(&list, 0), |()| "done".into());
    show("a directory", all_bytes(&data), |b| b.len().to_string());
    let scratch = std::env::current_exe().unwrap().with_extension("written");
    show("written", written(&scratch), |t| t);
    show("moved", moved(&scratch), |t| t);
    for name in ["points.txt", "dangles.txt", "patterns.txt", "nothing"] {
        println!("{name}: {:?}", pointed_at(&data, name));
    }
}
