use tokio::sync::broadcast;

use crate::models::IdentificationEvent;

const CHANNEL_CAPACITY: usize = 256;

/// Fan-out of identification progress frames to all SSE subscribers.
///
/// A slow client only misses old frames (broadcast lag), never blocks workers.
#[derive(Clone)]
pub struct IdentificationEvents {
    tx: broadcast::Sender<IdentificationEvent>,
}

impl IdentificationEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<IdentificationEvent> {
        self.tx.subscribe()
    }

    pub(crate) fn publish(&self, event: IdentificationEvent) {
        // Zero receivers is the normal case; a lagged receiver just drops frames.
        let _ = self.tx.send(event);
    }
}

impl Default for IdentificationEvents {
    fn default() -> Self {
        Self::new()
    }
}
