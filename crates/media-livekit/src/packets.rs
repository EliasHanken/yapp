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
            // LiveKit takes no addressees for everyone.
            if to.is_empty() {
                return Err(CallError::Packet("it was for nobody".into()));
            }
            let packet = DataPacket {
                payload: packet,
                topic: Some(TOPIC.into()),
                reliable: true,
                destination_identities: to.into_iter().map(Into::into).collect(),
            };
            let sent = me.publish_data(packet).await;
            sent.map_err(|e| CallError::Packet(e.to_string()))
        })
    }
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
