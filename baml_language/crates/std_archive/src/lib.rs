#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

mod compress;
mod extract;
mod paths;
mod scan;

use std::path::Path;

use baml_native_rt::host::payload_fits;
use std_rawfs::{Fs, spawn_blocking};

use crate::{
    bindings::{
        OwnedThrow,
        archive::Format,
        errors::{InvalidArgument, Io},
    },
    paths::archive_path,
    scan::{Kind, append, scan},
};

pub struct Natives;

fn io_err(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::archive::Rust for Natives {
    async fn _extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
        max_expanded_bytes: i64,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        Ok(Fs::run("baml.archive.extract", move |fs| async move {
            let limit = expansion_limit(max_expanded_bytes);
            extract::extract(&fs, data, format, &destination, limit).await
        })
        .await?)
    }

    async fn _read_file(
        data: Vec<u8>,
        format: Format,
        name: String,
        max_expanded_bytes: i64,
    ) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        let limit = expansion_limit(max_expanded_bytes);
        let bytes = spawn_blocking(move || read_file(&data, format, &name, limit))
            .await
            .map_err(io_err)?;
        // Once more, because the archive may have stated a smaller size.
        check_fits(bytes.len() as u64).map_err(io_err)?;
        Ok(bytes)
    }

    async fn _entries(
        data: Vec<u8>,
        format: Format,
        max_expanded_bytes: i64,
    ) -> Result<Vec<String>, OwnedThrow<Io::Owned>> {
        let limit = expansion_limit(max_expanded_bytes);
        spawn_blocking(move || entries(&data, format, limit))
            .await
            .map_err(io_err)
    }
}

fn invalid_argument(message: String) -> OwnedThrow<InvalidArgument::Owned> {
    OwnedThrow::Error(InvalidArgument::Owned { message })
}

impl crate::bindings::compress::Rust for Natives {
    async fn _gzip(
        data: Vec<u8>,
        level: i64,
    ) -> Result<Vec<u8>, OwnedThrow<InvalidArgument::Owned>> {
        let bytes = spawn_blocking(move || compress::gzip(&data, level))
            .await
            .map_err(invalid_argument)?;
        check_output_fits("gzip", bytes)
    }

    async fn _gunzip(
        data: Vec<u8>,
        max_size: Option<i64>,
    ) -> Result<Vec<u8>, OwnedThrow<InvalidArgument::Owned>> {
        let bytes = spawn_blocking(move || compress::gunzip(&data, max_size))
            .await
            .map_err(invalid_argument)?;
        check_output_fits("gunzip", bytes)
    }
}

/// Fails if `bytes` are too big to return, which on wasm would end the program.
fn check_output_fits(
    function: &str,
    bytes: Vec<u8>,
) -> Result<Vec<u8>, OwnedThrow<InvalidArgument::Owned>> {
    if payload_fits(bytes.len()) {
        return Ok(bytes);
    }
    Err(invalid_argument(format!(
        "baml.compress.{function}: the output of {} bytes does not fit in the heap; raise the `maxHeapBytes` option",
        bytes.len()
    )))
}

/// `max_expanded_bytes` as a size; a negative one allows nothing.
fn expansion_limit(max_expanded_bytes: i64) -> u64 {
    u64::try_from(max_expanded_bytes).unwrap_or(0)
}

/// Fails if a file is too big to return, which on wasm would end the program.
fn check_fits(size: u64) -> Result<(), String> {
    if usize::try_from(size).is_ok_and(payload_fits) {
        return Ok(());
    }
    Err(format!(
        "The archived file of {size} bytes does not fit in the heap; raise the `maxHeapBytes` option"
    ))
}

fn read_file(data: &[u8], format: Format, name: &str, limit: u64) -> Result<Vec<u8>, String> {
    let wanted = archive_path(Path::new(name))?;
    let mut found = None;
    scan(data, format, limit, |member, body| {
        if member.kind == Kind::File && member.is_utf8 && member.path == wanted {
            check_fits(member.size)?;
            let mut bytes = Vec::new();
            append(body, &mut bytes)?;
            found = Some(bytes);
        }
        Ok(())
    })?;
    found.ok_or_else(|| format!("Archive does not contain file {name}"))
}

fn entries(data: &[u8], format: Format, limit: u64) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    scan(data, format, limit, |member, _| {
        match member.kind {
            Kind::File if !member.is_utf8 => return Err("Path is not valid UTF-8".to_owned()),
            Kind::File => names.push(member.path.to_string_lossy().replace('\\', "/")),
            Kind::Link => return Err("Unsafe archive link".to_owned()),
            Kind::Dir | Kind::Other => {}
        }
        Ok(())
    })?;
    Ok(names)
}

#[cfg(test)]
mod tests;
