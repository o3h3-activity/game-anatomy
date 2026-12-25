use disc_image::DiscTrack;
use md5::{Digest, Md5};

use crate::{ErrorKind, GameInfo, HashError, Platform};

/// The volume and ROM headers are the entire identity. Region checks and
/// executable code following them are not part of the hash.
pub(crate) struct Header([u8; 512]);

impl Header {
    pub(crate) fn read(track: &mut DiscTrack, explicit: bool) -> Result<Option<Self>, HashError> {
        let mut header = Self([0; 512]);
        if track.read_track_one_prefix(&mut header.0)? {
            // Console 39 shares rc_hash_sega_cd with console 9. Accept either
            // on request, but never identify a Sega CD as a Saturn by content.
            let marker = &header.0[..16];
            if marker == b"SEGA SEGASATURN " || (explicit && marker == b"SEGADISCSYSTEM  ") {
                return Ok(Some(header));
            }
        }

        if explicit {
            return Err(HashError::new(
                ErrorKind::UnsupportedMedia,
                "not a Sega Saturn disc: missing track 1 sector 0 signature",
            ));
        }

        Ok(None)
    }

    pub(crate) fn hash(&self) -> GameInfo {
        Platform::SegaSaturn.info(hex::encode(Md5::digest(self.0.as_slice())), None)
    }
}
