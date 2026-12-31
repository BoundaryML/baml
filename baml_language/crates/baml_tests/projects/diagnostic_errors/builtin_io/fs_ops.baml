// Test file system operations typecheck correctly

function ReadFile() -> string {
    own f = baml.fs.open("example.txt", "r");
    f.text()
}

function ReadFileInline() -> string {
    baml.fs.open("data.json", "r").text()
}

function ReadMultipleFiles() -> string {
    own f1 = baml.fs.open("file1.txt", "r");
    own f2 = baml.fs.open("file2.txt", "r");
    own content1 = f1.text();
    own content2 = f2.text();
    content1 + content2
}

function ReadAndClose() -> string {
    own f = baml.fs.open("example.txt", "r");
    own content = f.text();
    f.close();
    content
}

function ReadFileBytes() -> uint8array {
    own f = baml.fs.open("binary.dat", "r");
    f.bytes()
}

function ReadFileBytesInline() -> uint8array {
    baml.fs.open("image.png", "r").bytes()
}

function ReadFileBytesAndClose() -> uint8array {
    own f = baml.fs.open("binary.dat", "r");
    own data = f.bytes();
    f.close();
    data
}

function ReadChunk() -> uint8array? {
    own f = baml.fs.open("log.txt", "r");
    f.read(512)
}

function ReadChunkBytes() -> uint8array {
    own f = baml.fs.open("data.bin", "r");
    f.read(4096) ?? b""
}

function WriteFile() -> int {
    baml.fs.write("output.txt", "hello")
}

function WriteFileBytes() -> int {
    own data = baml.fs.open("source.bin", "r").bytes();
    baml.fs.write_bytes("output.bin", data)
}

function SeekAndRead() -> string {
    own f = baml.fs.open("data.txt", "r+");
    f.seek_from("start", 10);
    f.text()
}

function FileWrite() -> int {
    own f = baml.fs.open("data.txt", "r+");
    f.write("hello")
}

function FileWriteBytes() -> int {
    own f = baml.fs.open("data.bin", "r+");
    own data = f.bytes();
    f.seek_from("start", 0);
    f.write(data)
}

function Append() -> int {
    own f = baml.fs.open("log.txt", "a");
    f.write("line\n")
}

function AppendAndRead() -> string {
    own f = baml.fs.open("log.txt", "a+");
    f.write("line\n");
    f.seek_from("start", 0);
    f.text()
}

function Exists() -> bool {
    baml.fs.exists("maybe.txt")
}

function Remove() -> null {
    baml.fs.remove("stale.txt")
}

function Size() -> int {
    baml.fs.size("data.bin")
}

function ReadDir() -> baml.fs.DirEntry[] {
    baml.fs.read_dir("some/path")
}
