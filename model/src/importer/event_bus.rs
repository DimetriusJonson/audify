use tokio::sync::broadcast;

use crate::models::ImportEvent;

const CHANNEL_CAPACITY: usize = 256;

/// Fan-out of import progress frames to all SSE subscribers.
///
/// A slow client only misses old frames (broadcast lag), never blocks the importer.
#[derive(Clone)]
pub struct ImportEvents {
    tx: broadcast::Sender<ImportEvent>,
}

impl ImportEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ImportEvent> {
        self.tx.subscribe()
    }

    pub(crate) fn publish(&self, event: ImportEvent) {
        // Zero receivers is the normal case; a lagged receiver just drops frames.
        let _ = self.tx.send(event);
    }
}

impl Default for ImportEvents {
    fn default() -> Self {
        Self::new()
    }
}
