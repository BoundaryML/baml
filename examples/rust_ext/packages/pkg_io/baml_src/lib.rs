use baml_pkg_io::impls;

baml_pkg_io::link!(pub struct Package);

impl impls::root::Namespace for Package {
    type EchoServer = echo_server::EchoServer;
    type FileStore = file_store::FileStore;
}
