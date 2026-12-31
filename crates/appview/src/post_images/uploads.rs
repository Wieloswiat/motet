//! Encode each image once. The durable request contains blob pins, not browser JPEGs.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use motet_lexicons::at_motet_pilot_imagedefs::Upload;
use motet_xrpc::XrpcError;
use serde::de::{Error as _, SeqAccess, Visitor};
use serde_json::{Value, json};

use super::{MAX_IMAGES, jpeg, valid_alt};
use crate::api::invalid;
use crate::auth::pds::PdsError;

pub(crate) struct Uploads(Vec<Upload>);

// Refuse a fifth entry without allocating the rest of a large array. Only omission means no images.
pub(crate) fn decode_uploads<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Uploads>, D::Error> {
    struct Gallery;

    impl<'de> Visitor<'de> for Gallery {
        type Value = Uploads;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("one to four images with descriptions")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Uploads, A::Error> {
            let mut uploads = Vec::with_capacity(MAX_IMAGES);
            while let Some(entry) = entries.next_element::<Upload>()? {
                if uploads.len() == MAX_IMAGES
                    || !entry.extra.is_empty()
                    || !valid_alt(&entry.alt)
                    || entry.jpeg.len() > jpeg::MAX_ENCODED
                {
                    return Err(A::Error::custom("invalid image"));
                }
                uploads.push(entry);
            }
            if uploads.is_empty() {
                return Err(A::Error::custom("empty gallery"));
            }
            Ok(Uploads(uploads))
        }
    }

    deserializer.deserialize_seq(Gallery).map(Some)
}

pub(crate) struct Prepared {
    pub(crate) images: Value,
    pub(crate) uploads: Value,
}

impl Uploads {
    pub(crate) async fn prepare(&self) -> Result<Prepared, XrpcError> {
        let mut images = Vec::with_capacity(self.0.len());
        let mut uploads = Vec::with_capacity(self.0.len());
        for entry in &self.0 {
            let source = STANDARD.decode(&entry.jpeg).map_err(|_| invalid("JPEG"))?;
            let bytes = jpeg::sanitize(source).await?.ok_or_else(|| invalid("JPEG"))?;
            images.push(json!({"image": jpeg::blob(&bytes), "alt": entry.alt}));
            uploads.push(Value::String(STANDARD.encode(bytes)));
        }
        Ok(Prepared {
            images: Value::Array(images),
            uploads: Value::Array(uploads),
        })
    }
}

pub(crate) struct Pending(Vec<u8>);

impl Pending {
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

// Never re-encode on retry. A second lossy conversion can change the blob and the post CID.
pub(crate) fn pending(payload: &Value) -> Result<Vec<Pending>, PdsError> {
    let Some(uploads) = payload.get("uploads") else {
        // Edits can retain old blob references, but never upload anything.
        return Ok(Vec::new());
    };
    let uploads = uploads.as_array().ok_or(PdsError::InvalidRequest)?;
    let images = payload
        .pointer("/record/images")
        .and_then(Value::as_array)
        .filter(|images| (1..=MAX_IMAGES).contains(&images.len()) && images.len() == uploads.len())
        .ok_or(PdsError::InvalidRequest)?;
    let mut pending = Vec::with_capacity(images.len());
    for (upload, image) in uploads.iter().zip(images) {
        let encoded = upload
            .as_str()
            .filter(|data| data.len() <= jpeg::MAX_ENCODED)
            .ok_or(PdsError::InvalidRequest)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| PdsError::InvalidRequest)?;
        if bytes.is_empty() || image.get("image") != Some(&json!(jpeg::blob(&bytes))) {
            return Err(PdsError::InvalidRequest);
        }
        pending.push(Pending(bytes));
    }
    Ok(pending)
}
