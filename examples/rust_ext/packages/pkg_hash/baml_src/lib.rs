use baml_pkg_hash::{AsyncBaml, BamlStr, Throws, impls};
use sha2::{Digest, Sha256};

baml_pkg_hash::link!(pub struct Package);

impl impls::root::Namespace for Package {
    async fn sha256_hex(baml: &mut AsyncBaml<'_>, input: BamlStr) -> Result<BamlStr, Throws> {
        let digest = baml
            .spawn_blocking(move || hex::encode(Sha256::digest(input.as_bytes())))
            .await;
        Ok(digest.into())
    }

    async fn sha256_prefix(
        baml: &mut AsyncBaml<'_>,
        input: BamlStr,
        prefix_len: i64,
    ) -> Result<BamlStr, Throws> {
        let digest = Self::sha256_hex(baml, input).await?;
        let length = prefix_len.clamp(0, 64) as usize;
        Ok(digest[..length].into())
    }
}
