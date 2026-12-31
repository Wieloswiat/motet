//! The same bounded pixel conversion protects both public portraits and attachments.

use atproto_dasl::cid::compute_raw_cid;
#[cfg(test)]
use image::codecs::jpeg::JpegEncoder;
use motet_lexicons::{Blob, CidLink};
use motet_xrpc::XrpcError;
use tokio::sync::Semaphore;

use crate::auth::{Server, pds::MAX_PORTRAIT_BYTES};

pub(crate) const MAX_ENCODED: usize = MAX_PORTRAIT_BYTES.div_ceil(3) * 4;
pub(crate) const MIME: &str = "image/jpeg";

pub(crate) fn blob(data: &[u8]) -> Blob {
    Blob {
        kind: "blob".into(),
        reference: CidLink {
            link: compute_raw_cid(data).to_string(),
        },
        mime_type: MIME.into(),
        size: data.len() as u64,
    }
}

fn raster(bytes: &[u8]) -> Option<Vec<u8>> {
    motet_media::raster(bytes, MAX_PORTRAIT_BYTES, 1024)
}

pub(crate) async fn sanitize(bytes: Vec<u8>) -> Result<Option<Vec<u8>>, XrpcError> {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let permit = SLOTS.acquire().await.map_err(|_| XrpcError::Internal)?;
    tokio::task::spawn_blocking(move || {
        // A timeout must not free a slot while the decoder is still running.
        let _slot = permit;
        raster(&bytes)
    })
    .await
    .map_err(|_| XrpcError::Internal)
}

// Even a CID-verified blob may come from another client and contain private metadata.
pub(crate) async fn read(server: &Server, author: &str, blob: &Blob) -> Result<Vec<u8>, XrpcError> {
    let source = server
        .public_jpeg(author, blob)
        .await
        .map_err(|_| XrpcError::NotFound)?;
    sanitize(source).await?.ok_or(XrpcError::NotFound)
}

#[cfg(test)]
pub(crate) fn fixture(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    JpegEncoder::new(&mut bytes)
        .encode_image(&image::RgbImage::new(width, height))
        .unwrap();
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Forwarding the source would publish hidden comments and make retries depend on metadata.
    #[test]
    fn only_pixels_survive_publication_and_the_same_pixels_keep_their_pin() {
        let mut original = fixture(17, 23);
        let clean = raster(&original).unwrap();
        original.splice(2..2, [0xff, 0xfe, 0, 6, b'h', b'o', b'm', b'e']);
        assert_eq!(raster(&original).unwrap(), clean);
        let view = image::load_from_memory(&clean).unwrap();
        assert_eq!((view.width(), view.height()), (17, 23));
        assert!(raster(&fixture(1025, 1)).is_none());
        assert!(raster(&fixture(1, 1025)).is_none());
        assert!(raster(b"\xff\xd8<svg/>\xff\xd9").is_none());
    }
}
