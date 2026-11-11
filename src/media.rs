use std::io;

use disc_image::DiscImage;
use iso9660::{ISO_SECTOR, SectorSource};

/// Adapts a [`DiscImage`] to [`SectorSource`]; the orphan rule forbids a direct
/// impl here because both the trait and the type are foreign to this crate.
pub(crate) struct DiscSectors(pub(crate) DiscImage);

impl SectorSource for DiscSectors {
    fn read_lba(&mut self, lba: u64) -> io::Result<[u8; ISO_SECTOR]> {
        self.0.read_lba(lba)
    }

    fn stream_extent<F>(&mut self, lba: u64, size: u64, feed: F) -> io::Result<u64>
    where
        F: FnMut(&[u8]),
    {
        self.0.stream_extent(lba, size, feed)
    }
}

pub(crate) type TargetedIso<'a> = iso9660::TargetedIso<'a, DiscSectors>;
