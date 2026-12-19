#![allow(clippy::disallowed_methods)]

use std::process::{Command, exit};

fn main() {
    for (from, to) in [
        ("BAML_SCCACHE_R2_ACCESS_KEY_ID", "AWS_ACCESS_KEY_ID"),
        ("BAML_SCCACHE_R2_SECRET_ACCESS_KEY", "AWS_SECRET_ACCESS_KEY"),
    ] {
        if let Some(value) = std::env::var_os(from) {
            unsafe { std::env::set_var(to, value) };
        }
    }

    let args = std::env::args_os().skip(1);

    match Command::new("sccache").args(args).status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(err) => {
            eprintln!("baml-sccache: failed to spawn sccache: {err}");
            exit(127);
        }
    }
}
