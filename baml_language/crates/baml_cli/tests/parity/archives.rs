//! `baml.archive`. Every call runs in an empty directory of its own.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function extract_zip(data: string) -> int { baml.archive.extract(uint8array.from_base64(data), "zip", "o"); baml.fs.read_dir("o").length() }
function extract_mtime(data: string) -> bool {
    baml.archive.extract(uint8array.from_base64(data), "tar.gz", "o");
    (baml.fs.metadata("o/a").modified_ms ?? 0) == 1000000000000
}
function read_tar(data: string, name: string) -> int { baml.archive.read_file(uint8array.from_base64(data), "tar.gz", name).length() }

"#,
    rows: &[
        // Two entries of the same name. Listing the names fails as well.
        json!("extract_zip", r#"{"data":"UEsDBBQAAAAAAAAAIQC379yDAQAAAAEAAAABAAAAYTFQSwMEFAAAAAAAAAAhAA2+1RoBAAAAAQAAAAEAAABhMlBLAQIUAxQAAAAAAAAAIQC379yDAQAAAAEAAAABAAAAAAAAAAAAAACkgQAAAABhUEsBAhQDFAAAAAAAAAAhAA2+1RoBAAAAAQAAAAEAAAAAAAAAAAAAAKSBIAAAAGFQSwUGAAAAAAIAAgBeAAAAQAAAAAAA"}"#, throws("Archive contains duplicate entries")),
        json!("extract_zip", r#"{"data":"UEsDBBQAAAAAAAAAIQCGphA2BQAAAAUAAAAJAAAAZGlyL3gudHh0aGVsbG9QSwECFAMUAAAAAAAAACEAhqYQNgUAAAAFAAAACQAAAAAAAAAAAAAApAEAAAAAZGlyL3gudHh0UEsFBgAAAAABAAEANwAAACwAAAAAAA=="}"#, prints("1")),
        // A file last changed in 2001.
        json!("extract_mtime", r#"{"data":"H4sIAAAAAAAC/0tkoD0wAAIzExMwDQToNBAYMhiYG5uYmZqYQsTNDE0MGRQM6OA2htLiksQioJUMIxMYMoyCUTAKRsEoGIkAAH8/HIMACAAA"}"#, prints("true")),
        // Another entry has a name that is not UTF-8.
        json!("read_tar", r#"{"data":"H4sIAAAAAAAC/+3Tuw2AMAwE0BuFEWLi2PNkBT7zBws6eiIk32tOcnNuruN7JZjqneGdQVC8qjVtz91EBUuZ8BvO/ehbVCInAWU2/rn/6s79z7ByAkREKV0r5B4uAAwAAA==","name":"a"}"#, prints("1")),
    ],
};
