fn update(mut bytes: &mut [u8], start: Option<usize>) -> Option<u8> {
    let pos = start?;
    bytes = &mut bytes[pos..];
    if bytes.get(0) == Some(&b'a') {
        bytes[0] = b'z';
    }
    bytes = &mut bytes[1..];
    Some(bytes[0])
}

#[test]
fn writes_reach_the_backing_buffer() {
    let mut data = Vec::from("cab");
    assert_eq!(update(&mut data, Some(1)), Some(b'b'));
    assert_eq!(data, b"czb".to_vec());
}

#[test]
fn missing_start_returns_before_writing() {
    let mut data = Vec::from("ab");
    assert_eq!(update(&mut data, None), None);
    assert_eq!(data, b"ab".to_vec());
}
