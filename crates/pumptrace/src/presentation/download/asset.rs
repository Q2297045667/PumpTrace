use crate::presentation::materials::Dictionary;
use anyhow::{Result, ensure};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Deserialize)]
pub(super) struct Asset {
    hash: String,
    size: usize,
}

impl Asset {
    pub(super) fn decode(&self, bytes: &[u8]) -> Result<Dictionary> {
        ensure!(bytes.len() == self.size, "incorrect language asset size");
        ensure!(
            format!("{:x}", Sha1::digest(bytes)) == self.hash,
            "incorrect language asset hash"
        );
        let mut entries: Dictionary = serde_json::from_slice(bytes)?;
        entries.retain(|key, _| {
            key.starts_with("item.minecraft.") || key.starts_with("block.minecraft.")
        });
        entries.shrink_to_fit();
        Ok(entries)
    }

    pub(super) fn cached(&self, path: &Path) -> Result<Dictionary> {
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(self.size as u64 + 1)
            .read_to_end(&mut bytes)?;
        self.decode(&bytes)
    }

    #[cfg(target_os = "wasi")]
    pub(super) async fn fetch(&self) -> Result<Vec<u8>> {
        use wasip3::{
            http::{
                client,
                types::{Headers, Request, RequestOptions, Response, Scheme},
            },
            wit_bindgen::StreamResult,
            wit_future,
        };

        const TIMEOUT_NS: u64 = 5_000_000_000;
        let options = RequestOptions::new();
        options.set_connect_timeout(Some(TIMEOUT_NS))?;
        options.set_first_byte_timeout(Some(TIMEOUT_NS))?;
        options.set_between_bytes_timeout(Some(TIMEOUT_NS))?;
        let (tx, trailers) = wit_future::new(|| Ok(None));
        drop(tx);
        let (request, _sent) = Request::new(Headers::new(), None, trailers, Some(options));
        let path = format!("/{}/{}", &self.hash[..2], self.hash);
        request
            .set_scheme(Some(&Scheme::Https))
            .and_then(|()| request.set_authority(Some("resources.download.minecraft.net")))
            .and_then(|()| request.set_path_with_query(Some(&path)))
            .map_err(|()| anyhow::anyhow!("invalid Mojang asset request"))?;

        let response = client::send(request).await?;
        ensure!(
            response.get_status_code() == 200,
            "HTTP {}",
            response.get_status_code()
        );
        let (tx, result) = wit_future::new(|| Ok(()));
        drop(tx);
        let (mut stream, trailers) = Response::consume_body(response, result);
        let mut body = Vec::with_capacity(self.size + 1);
        loop {
            let (state, bytes) = stream.read(body).await;
            ensure!(bytes.len() <= self.size, "oversized language asset");
            body = bytes;
            match state {
                StreamResult::Complete(_) => {}
                StreamResult::Dropped => break,
                StreamResult::Cancelled => anyhow::bail!("language download cancelled"),
            }
        }
        trailers.await?;
        Ok(body)
    }

    #[cfg(not(target_os = "wasi"))]
    pub(super) async fn fetch(&self) -> Result<Vec<u8>> {
        anyhow::bail!("language downloads require WASI HTTP")
    }
}

pub(super) fn cache(directory: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(directory)?;
    let tmp = path.with_extension("tmp");
    if tmp.try_exists()? {
        fs::remove_file(&tmp)?;
    }
    fs::File::create_new(&tmp)?.write_all(bytes)?;
    fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_verified_assets_and_keeps_materials() -> Result<()> {
        let bytes = br#"{"item.minecraft.diamond":"Diamond","gui.no":"No"}"#;
        let asset = Asset {
            hash: format!("{:x}", Sha1::digest(bytes)),
            size: bytes.len(),
        };
        let dict = asset.decode(bytes)?;
        assert_eq!(dict.len(), 1);
        assert_eq!(dict["item.minecraft.diamond"], "Diamond");
        assert!(asset.decode(&bytes[1..]).is_err());
        let mut tampered = *bytes;
        tampered[30] = b'X';
        assert!(asset.decode(&tampered).is_err());
        Ok(())
    }
}
