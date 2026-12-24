//! Ogg files of any codec, for a decoder that has no reader of its own.

use crate::Error;
use crate::page::{NO_PACKET_ENDS, Page};
use crate::read::Packets;

/// Gives `each` every packet of the file `bytes`, its headers too, and says at which position
/// the file claims to end, counted as its codec does. One stream, whole and in order; a
/// packet is no larger than the file. An error of `each` ends it.
pub fn packets<E: From<Error>>(
    bytes: &[u8],
    mut each: impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<u64, E> {
    let mut packets = Packets::of_up_to(bytes.len());
    let (mut rest, mut before, mut position) = (bytes, None::<Page>, 0);
    while !rest.is_empty() {
        let (page, after) = Page::read(rest)?;
        rest = after;
        match before {
            None if page.first => {}
            None => return Err(Error::Page.into()),
            Some(before) if before.last || page.first || page.stream != before.stream => {
                return Err(Error::SeveralStreams.into());
            }
            Some(before) if page.number != before.number.wrapping_add(1) => {
                return Err(Error::Order.into());
            }
            Some(_) => {}
        }
        packets.of(&page, &mut each)?;
        if page.position != NO_PACKET_ENDS {
            position = page.position;
        }
        before = Some(page);
    }
    if packets.open || before.is_none() {
        return Err(Error::Truncated.into());
    }
    Ok(position)
}
