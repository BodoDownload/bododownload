use bododownload_engine::{DownloadState, TransferEnded};

#[derive(Default)]
pub(crate) struct TransferBatch {
    completed: usize,
    interrupted: bool,
}

impl TransferBatch {
    pub(crate) fn interrupt(&mut self) {
        self.interrupted = true;
    }

    pub(crate) fn finished(&mut self, event: &TransferEnded) -> bool {
        match event.state {
            DownloadState::Completed => self.completed += 1,
            _ => self.interrupted = true,
        }
        if !event.queue_idle {
            return false;
        }
        let batch = std::mem::take(self);
        batch.completed > 1 && !batch.interrupted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(state: DownloadState, queue_idle: bool) -> TransferEnded {
        TransferEnded {
            id: String::new(),
            file_name: String::new(),
            state,
            queue_idle,
        }
    }

    #[test]
    fn only_summarizes_a_successful_batch_of_multiple_transfers() {
        let mut batch = TransferBatch::default();
        assert!(!batch.finished(&event(DownloadState::Completed, true)));
        assert!(!batch.finished(&event(DownloadState::Completed, false)));
        assert!(batch.finished(&event(DownloadState::Completed, true)));
        assert!(!batch.finished(&event(DownloadState::Completed, false)));
        assert!(!batch.finished(&event(DownloadState::Failed, false)));
        assert!(!batch.finished(&event(DownloadState::Completed, true)));
    }
}
