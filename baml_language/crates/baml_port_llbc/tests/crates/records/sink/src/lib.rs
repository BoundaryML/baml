//! A logger that prints each record, kept in Rust: `log` holds it in a
//! static that this crate and the ported one both reach.

struct Printer;

impl log::Log for Printer {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            println!(
                "{} {} {}:{} {}",
                record.level(),
                record.target(),
                record.module_path().unwrap_or("?"),
                record.line().is_some(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

static PRINTER: Printer = Printer;

pub fn install() {
    log::set_logger(&PRINTER).expect("no logger was set");
    log::set_max_level(log::LevelFilter::Debug);
    log::info!("installed");
}
