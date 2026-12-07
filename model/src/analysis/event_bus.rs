use tokio::sync::broadcast;

use crate::models::AnalysisEvent;

const CHANNEL_CAPACITY: usize = 256;

/// Fan-out of analysis progress frames to all SSE subscribers.
///
/// A slow client only misses old frames (broadcast lag), never blocks workers.
#[derive(Clone)]
pub struct AnalysisEvents {
    tx: broadcast::Sender<AnalysisEvent>,
}

impl AnalysisEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AnalysisEvent> {
        self.tx.subscribe()
    }

    pub(crate) fn publish(&self, event: AnalysisEvent) {
        // Zero receivers is the normal case; a lagged receiver just drops frames.
        let _ = self.tx.send(event);
    }
}

impl Default for AnalysisEvents {
    fn default() -> Self {
        Self::new()
    }
}
