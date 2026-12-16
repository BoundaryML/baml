use std::{io, sync::Arc};

use baml_pkg_io::{AsyncBaml, BamlStr, Throws, impls, root::IoError};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

/// Answers each line it gets with the same line after a prefix.
pub struct EchoServer {
    port: u16,
    task: JoinHandle<()>,
}

impl Drop for EchoServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_line(stream: &mut TcpStream) -> io::Result<String> {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).await?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

async fn answer(mut stream: TcpStream, prefix: BamlStr) -> io::Result<()> {
    let line = read_line(&mut stream).await?;
    stream
        .write_all(format!("{prefix}:{line}\n").as_bytes())
        .await
}

async fn serve(listener: TcpListener, prefix: BamlStr) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(answer(stream, prefix.clone()));
    }
}

async fn start(prefix: BamlStr) -> io::Result<EchoServer> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    Ok(EchoServer {
        port: listener.local_addr()?.port(),
        task: tokio::spawn(serve(listener, prefix)),
    })
}

async fn send(port: u16, message: BamlStr) -> io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    stream.write_all(format!("{message}\n").as_bytes()).await?;
    read_line(&mut stream).await
}

impl impls::root::EchoServer for EchoServer {
    async fn start(
        baml: &mut AsyncBaml<'_>,
        prefix: BamlStr,
    ) -> Result<Arc<Self>, Throws<IoError>> {
        let server = baml.tokio_spawn(start(prefix)).await;
        Ok(Arc::new(server.map_err(IoError::from_display)?))
    }

    fn port(self: Arc<Self>) -> i64 {
        self.port.into()
    }

    async fn roundtrip(
        self: Arc<Self>,
        baml: &mut AsyncBaml<'_>,
        message: BamlStr,
    ) -> Result<BamlStr, Throws<IoError>> {
        let reply = baml.tokio_spawn(send(self.port, message)).await;
        Ok(reply.map_err(IoError::from_display)?.into())
    }
}
