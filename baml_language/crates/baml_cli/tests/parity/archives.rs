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
function expand(data: string, format: "tar.gz" | "zip", limit: int) -> string {
    let archive = uint8array.from_base64(data);
    let read = baml.archive.read_file(archive, format, "a", max_expanded_bytes = limit).length()
        catch (e) { baml.errors.Io => e.message };
    let listed = baml.archive.entries(archive, format, max_expanded_bytes = limit).length()
        catch (e) { baml.errors.Io => e.message };
    let extracted = {
        baml.archive.extract(archive, format, "o", max_expanded_bytes = limit);
        baml.fs.size("o/a")
    } catch (e) { baml.errors.Io => e.message };
    `${read}|${listed}|${extracted}`
}
"#,
    rows: &[
        // Two entries of the same name. Listing the names fails as well.
        json!("extract_zip", r#"{"data":"UEsDBBQAAAAAAAAAIQC379yDAQAAAAEAAAABAAAAYTFQSwMEFAAAAAAAAAAhAA2+1RoBAAAAAQAAAAEAAABhMlBLAQIUAxQAAAAAAAAAIQC379yDAQAAAAEAAAABAAAAAAAAAAAAAACkgQAAAABhUEsBAhQDFAAAAAAAAAAhAA2+1RoBAAAAAQAAAAEAAAAAAAAAAAAAAKSBIAAAAGFQSwUGAAAAAAIAAgBeAAAAQAAAAAAA"}"#, throws("Archive contains duplicate entries")),
        json!("extract_zip", r#"{"data":"UEsDBBQAAAAAAAAAIQCGphA2BQAAAAUAAAAJAAAAZGlyL3gudHh0aGVsbG9QSwECFAMUAAAAAAAAACEAhqYQNgUAAAAFAAAACQAAAAAAAAAAAAAApAEAAAAAZGlyL3gudHh0UEsFBgAAAAABAAEANwAAACwAAAAAAA=="}"#, prints("1")),
        // A file last changed in 2001.
        json!("extract_mtime", r#"{"data":"H4sIAAAAAAAC/0tkoD0wAAIzExMwDQToNBAYMhiYG5uYmZqYQsTNDE0MGRQM6OA2htLiksQioJUMIxMYMoyCUTAKRsEoGIkAAH8/HIMACAAA"}"#, prints("true")),
        // Another entry has a name that is not UTF-8.
        json!("read_tar", r#"{"data":"H4sIAAAAAAAC/+3Tuw2AMAwE0BuFEWLi2PNkBT7zBws6eiIk32tOcnNuruN7JZjqneGdQVC8qjVtz91EBUuZ8BvO/ehbVCInAWU2/rn/6s79z7ByAkREKV0r5B4uAAwAAA==","name":"a"}"#, prints("1")),
        // 100,000 zeros.
        json!("expand", r#"{"data":"UEsDBBQAAAAIAAAAIQB9lRHUcgAAAKCGAQABAAAAYe3BMQEAAADCoPVPbQ0PoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIBXA1BLAQIUAxQAAAAIAAAAIQB9lRHUcgAAAKCGAQABAAAAAAAAAAAAAACAAQAAAABhUEsFBgAAAAABAAEALwAAAJEAAAAAAA==","format":"zip","limit":99999}"#, prints("The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`|The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`|The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`")),
        json!("expand", r#"{"data":"UEsDBBQAAAAIAAAAIQB9lRHUcgAAAKCGAQABAAAAYe3BMQEAAADCoPVPbQ0PoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIBXA1BLAQIUAxQAAAAIAAAAIQB9lRHUcgAAAKCGAQABAAAAAAAAAAAAAACAAQAAAABhUEsFBgAAAAABAAEALwAAAJEAAAAAAA==","format":"zip","limit":100000}"#, prints("100000|1|100000")),
        json!("expand", r#"{"data":"H4sIALKTNWsC/+3OywmAMBQEwFeKJSQxpJ+04Kd/g4hgAXqQmcvCXnZ7vC8NrdYzh2fOaS717q6+5VxiSh98i33d+jImAwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA+LsDWh1AvACQAQA=","format":"tar.gz","limit":99999}"#, prints("The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`|The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`|The archive expands to more than the limit of 99999 bytes; raise `max_expanded_bytes`")),
        json!("expand", r#"{"data":"H4sIALKTNWsC/+3OywmAMBQEwFeKJSQxpJ+04Kd/g4hgAXqQmcvCXnZ7vC8NrdYzh2fOaS717q6+5VxiSh98i33d+jImAwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA+LsDWh1AvACQAQA=","format":"tar.gz","limit":100000}"#, prints("100000|1|100000")),
        // The same ZIP, with headers that say 10 bytes. Listing expands nothing. On Windows
        // the error has another path separator.
        json!("expand", r#"{"data":"UEsDBBQAAAAIAAAAIQB9lRHUcgAAAAoAAAABAAAAYe3BMQEAAADCoPVPbQ0PoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIBXA1BLAQIUAxQAAAAIAAAAIQB9lRHUcgAAAAoAAAABAAAAAAAAAAAAAACAAQAAAABhUEsFBgAAAAABAAEALwAAAJEAAAAAAA==","format":"zip","limit":50000}"#, prints("The archive expands to more than the limit of 50000 bytes; raise `max_expanded_bytes`|1|Failed to extract 'o/a': The archive expands to more than the limit of 50000 bytes; raise `max_expanded_bytes`")).on_unix(),
    ],
};
