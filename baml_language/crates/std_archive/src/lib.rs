#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

mod extract;
mod paths;
mod scan;

use std::path::Path;

use std_rawfs::{Fs, spawn_blocking};

use crate::{
    bindings::{OwnedThrow, archive::Format, errors::Io},
    paths::archive_path,
    scan::{Kind, append, scan},
};

pub struct Natives;

fn io_err(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::archive::Rust for Natives {
    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        Ok(Fs::run("baml.archive.extract", move |fs| async move {
            extract::extract(&fs, &data, format, &destination).await
        })
        .await?)
    }

    async fn read_file(
        data: Vec<u8>,
        format: Format,
        name: String,
    ) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        spawn_blocking(move || read_file(&data, format, &name))
            .await
            .map_err(io_err)
    }

    async fn entries(data: Vec<u8>, format: Format) -> Result<Vec<String>, OwnedThrow<Io::Owned>> {
        spawn_blocking(move || entries(&data, format))
            .await
            .map_err(io_err)
    }
}

fn read_file(data: &[u8], format: Format, name: &str) -> Result<Vec<u8>, String> {
    let wanted = archive_path(Path::new(name))?;
    let mut found = None;
    scan(data, format, |member, body| {
        if member.kind == Kind::File && member.path == wanted {
            let mut bytes = Vec::new();
            append(body, &mut bytes)?;
            found = Some(bytes);
        }
        Ok(())
    })?;
    found.ok_or_else(|| format!("Archive does not contain file {name}"))
}

fn entries(data: &[u8], format: Format) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    scan(data, format, |member, _| {
        match member.kind {
            Kind::File => names.push(
                member
                    .path
                    .to_str()
                    .ok_or("Path is not valid UTF-8")?
                    .replace('\\', "/"),
            ),
            Kind::Link => return Err("Unsafe archive link".to_owned()),
            Kind::Dir | Kind::Other => {}
        }
        Ok(())
    })?;
    Ok(names)
}

#[cfg(test)]
mod tests;
