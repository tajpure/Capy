//! Authenticated media storage for encrypted screenshots.
use super::*;
use anyhow::ensure;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;

pub(super) const IMAGE: &[u8; 8] = b"CAPYIMG\x01";
const MAX_MEDIA: u64 = 64 * 1024 * 1024;
const MAX_FILE: u64 = MAX_MEDIA + IMAGE.len() as u64 + 12 + 16;

pub(super) struct MediaKeys {
    image: [u8; 32],
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        // Do not leave the cached media key in its allocation after the DB closes.
        for byte in self.image.iter_mut() {
            unsafe { std::ptr::write_volatile(byte, 0) }
        }
    }
}

impl MediaKeys {
    pub(super) fn derive(hex: &str) -> Result<Option<Self>> {
        #[cfg(target_os = "macos")]
        {
            let raw: [u8; 32] = crate::bridge::decode_hex(hex)
                .and_then(|v| v.try_into().ok())
                .context("Invalid media key material")?;
            Ok(Some(Self {
                image: crate::bridge::derive_media_key(&raw, false),
            }))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = hex;
            Ok(None)
        }
    }
}

pub(super) fn transform(
    magic: &[u8; 8],
    key: Option<&MediaKeys>,
    path: &Path,
    bytes: &[u8],
    seal: bool,
) -> Result<Vec<u8>> {
    let key = key.context("Media encryption requires an unlocked database on macOS")?;
    let name = path.file_name().context("Missing media filename")?;
    let mut aad = magic.to_vec();
    aad.extend_from_slice(name.as_bytes());
    #[cfg(target_os = "macos")]
    {
        let input = if seal {
            ensure!(bytes.len() as u64 <= MAX_MEDIA, "Media too large");
            bytes
        } else {
            bytes
                .strip_prefix(magic)
                .context("Missing encrypted media header")?
        };
        let output = crate::bridge::crypt_media(seal, &key.image, &aad, input)?;
        if seal {
            Ok([magic.as_slice(), &output].concat())
        } else {
            Ok(output)
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, bytes, seal);
        anyhow::bail!("Media encryption requires macOS")
    }
}

pub(super) fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_FILE,
        "Invalid media size"
    );
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX_FILE, "Media too large");
    Ok(data)
}
