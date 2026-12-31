//! Packets of a shared terminal, over LiveKit's reliable data channel. LiveKit's server
//! passes one on only from someone it was told may send data, only to those it's addressed
//! to, and says itself who sent it.

use livekit::prelude::*;
use yapp_client_core::call::{BoxFuture, CallError, CallEvent, PacketLine};

/// What marks a packet as a terminal's.
const TOPIC: &str = "yapp.terminal";

/// The way out of the room you're in.
pub(crate) struct Packets(pub LocalParticipant);

impl PacketLine for Packets {
    fn send(&self, packet: Vec<u8>, to: Vec<String>) -> BoxFuture<'static, Result<(), CallError>> {
        let me = self.0.clone();
        Box::pin(async move {
            let sent = me.publish_data(addressed(packet, to)?).await;
            sent.map_err(|e| CallError::Packet(e.to_string()))
        })
    }
}

/// `packet` for those in `to`, and never for everyone in the call: a bot that plays there would
/// get it too, though it may hear nothing (`tests/bot_speaks.rs`).
fn addressed(packet: Vec<u8>, to: Vec<String>) -> Result<DataPacket, CallError> {
    // LiveKit takes no addressees for everyone.
    if to.is_empty() {
        return Err(CallError::Packet("it was for nobody".into()));
    }
    Ok(DataPacket {
        payload: packet,
        topic: Some(TOPIC.into()),
        reliable: true,
        destination_identities: to.into_iter().map(Into::into).collect(),
    })
}

/// What the room's `event` brings of a terminal, if it does.
pub(crate) fn received(event: &RoomEvent) -> Option<CallEvent> {
    match event {
        RoomEvent::DataReceived {
            payload,
            topic: Some(topic),
            kind: DataPacketKind::Reliable,
            participant: Some(from),
        } if topic == TOPIC => Some(CallEvent::Packet {
            from: from.identity().to_string(),
            packet: payload.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_for_nobody_isnt_sent_to_everyone() {
        assert!(addressed(b"ls".to_vec(), Vec::new()).is_err());
        let to = addressed(b"ls".to_vec(), vec!["ada".into()]).map(|p| p.destination_identities);
        assert_eq!(to.ok(), Some(vec!["ada".to_owned().into()]));
    }
}
