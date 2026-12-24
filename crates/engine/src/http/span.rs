//! The part of a file one connection fetches. Another connection can take over its far end.
use crate::Segment;
use std::sync::{Mutex, MutexGuard};
use tokio::time::Instant;

/// Less than this is not worth its own request.
pub(super) const MIN_PIECE: u64 = 128 * 1024;

pub(super) struct Span {
    pub(super) start: u64,
    state: Mutex<State>,
}

#[derive(Clone, Copy)]
pub(super) struct State {
    /// Where the current request began.
    pub(super) from: u64,
    /// The next byte to take from the network. Everything before it belongs to this connection.
    pub(super) next: u64,
    pub(super) end: u64,
    /// When the current request was sent. Empty while the range waits for its turn.
    pub(super) asked: Option<Instant>,
    /// When its first byte arrived.
    pub(super) answered: Option<Instant>,
}

impl State {
    pub(super) fn is_receiving(&self) -> bool {
        self.asked.is_some() && self.answered.is_some()
    }
}

pub(super) struct Taken {
    pub(super) bytes: usize,
    /// Another connection fetches the rest of this response.
    pub(super) cut: bool,
}

impl Span {
    pub(super) fn new(segment: &Segment) -> Self {
        let next = segment.start + segment.written;
        Self {
            start: segment.start,
            state: Mutex::new(State {
                from: next,
                next,
                end: segment.end,
                asked: None,
                answered: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("file span")
    }

    pub(super) fn state(&self) -> State {
        *self.lock()
    }

    /// Start a request at the last written byte. Returns the bytes to ask for.
    pub(super) fn ask(&self, written: u64) -> std::ops::Range<u64> {
        let mut state = self.lock();
        state.from = self.start + written;
        state.next = state.from;
        state.asked = Some(Instant::now());
        state.answered = None;
        state.from..state.end
    }

    pub(super) fn rest(&self) {
        self.lock().asked = None;
    }

    /// Claim bytes that arrived from a request that ends at `requested`.
    pub(super) fn take(&self, bytes: usize, requested: u64) -> Taken {
        let mut state = self.lock();
        state.answered.get_or_insert_with(Instant::now);
        let taken = (bytes as u64).min(state.end - state.next);
        state.next += taken;
        Taken {
            bytes: taken as usize,
            cut: state.next == state.end && state.end < requested,
        }
    }

    /// Keep the next `keep` bytes and give up the rest.
    pub(super) fn split(&self, keep: u64) -> Option<Segment> {
        let mut state = self.lock();
        let left = state.end - state.next;
        if left < 2 * MIN_PIECE {
            return None;
        }
        let start = state.next + keep.clamp(MIN_PIECE, left - MIN_PIECE);
        let end = std::mem::replace(&mut state.end, start);
        Some(Segment {
            start,
            end,
            written: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KIB: u64 = 1024;

    #[test]
    fn a_split_never_gives_away_bytes_that_already_arrived() {
        let span = Span::new(&Segment {
            start: 100,
            end: 100 + 1024 * KIB,
            written: 0,
        });
        let requested = span.ask(0).end;
        assert!(!span.take(600 * KIB as usize, requested).cut);
        // Asking to keep nothing still leaves a useful piece behind.
        let rest = span.split(0).unwrap();
        assert_eq!(rest.start, 100 + 728 * KIB);
        assert_eq!(rest.end, requested);
        // The response goes on past the new end. Only the bytes before it count.
        let taken = span.take(200 * KIB as usize, requested);
        assert_eq!(taken.bytes as u64, 128 * KIB);
        assert!(taken.cut);
        assert_eq!(span.take(1, requested).bytes, 0);
    }

    #[test]
    fn a_retry_asks_from_the_last_written_byte_to_the_new_end() {
        let span = Span::new(&Segment {
            start: 0,
            end: 1024 * KIB,
            written: 0,
        });
        let requested = span.ask(0).end;
        span.take(512 * KIB as usize, requested);
        let rest = span.split(256 * KIB).unwrap();
        assert_eq!(span.ask(300 * KIB), 300 * KIB..rest.start);
        assert!(!span.take(1, rest.start).cut);
    }

    #[test]
    fn a_short_rest_stays_whole() {
        let span = Span::new(&Segment {
            start: 0,
            end: 2 * MIN_PIECE - 1,
            written: 0,
        });
        assert!(span.split(MIN_PIECE).is_none());
        assert_eq!(span.state().end, 2 * MIN_PIECE - 1);
    }
}
