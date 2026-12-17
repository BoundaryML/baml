use baml_pkg_io::impls;

baml_pkg_io::link!(pub struct Package);

// <baml> Written by baml. Edits in here are replaced.
pub mod echo_server;
pub mod file_store;
// </baml>

impl impls::root::Namespace for Package {
    type EchoServer = echo_server::EchoServer;
    type FileStore = file_store::FileStore;
}
