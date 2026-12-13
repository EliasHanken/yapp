//! Post-commit fanout hub. Stub until the gateway (M0 plan, Task 6).

use std::sync::Arc;

use yapp_domain::ChannelId;
use yapp_protocol::gateway::ServerFrame;

/// Delivery counters returned by [`Hub::publish`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PublishStats {
    pub delivered: usize,
    pub killed_slow: usize,
}

#[derive(Debug, Default)]
pub struct Hub;

impl Hub {
    pub fn new(_queue_capacity: usize) -> Self {
        Hub
    }

    pub fn publish(&self, _channel: ChannelId, _frame: Arc<ServerFrame>) -> PublishStats {
        PublishStats::default()
    }
}
