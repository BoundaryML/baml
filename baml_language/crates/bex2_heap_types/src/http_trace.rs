//! Borrowed HTTP observations passed synchronously through the native Rust SDK.

pub struct HttpRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(String, String)],
    pub body: Option<&'a [u8]>,
}

#[derive(Clone, Copy)]
pub enum HttpEvent<'a> {
    Connection {
        status: i64,
        headers: &'a [(String, String)],
    },
    Body(&'a [u8]),
    Sse {
        event: Option<&'a str>,
        data: &'a str,
        id: Option<&'a str>,
    },
    Await,
    End,
    Close,
    Error,
    Drop,
}
