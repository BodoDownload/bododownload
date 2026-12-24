//! Batch transport chunks into bounded writes and account for bytes only after writing.
use super::span::{Span, Taken};
use super::{on_disk, read_chunk, WRITE_BATCH_BYTES};
use crate::{Engine, Error, Result};
use bytes::Bytes;
use reqwest::Response;
use std::{
    fs::File as StdFile,
    io::{self, Write},
    path::Path,
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
const WRITE_BATCH_SLICES: usize = 32;

pub(super) struct Progress<'a> {
    engine: &'a Engine,
    pub(super) id: &'a str,
    /// The range this connection fetches. A whole body has none.
    pub(super) span: Option<Arc<Span>>,
    pub(super) written: u64,
    /// The server answered the last request with the right range.
    pub(super) accepted: bool,
    guard: Option<(&'a Path, u64)>,
}

impl<'a> Progress<'a> {
    pub(super) fn new(
        engine: &'a Engine,
        id: &'a str,
        span: Option<Arc<Span>>,
        written: u64,
        guard: Option<(&'a Path, u64)>,
    ) -> Self {
        Self {
            engine,
            id,
            span,
            written,
            accepted: false,
            guard,
        }
    }

    pub(super) async fn copy(
        &mut self,
        response: &mut Response,
        file: &Arc<StdFile>,
        expected: Option<u64>,
        stop: &CancellationToken,
        permits: Option<&crate::Permits>,
    ) -> Result<()> {
        let mut received = 0_u64;
        let mut batch = WriteBatch::new();
        let requested = self
            .span
            .as_ref()
            .map(|span| span.state().from)
            .zip(expected);
        let requested = requested.map(|(from, length)| from + length);
        loop {
            let mut chunk = match read_chunk(response, stop).await {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(Error::Stopped) if requested.is_some() && expected != Some(received) => {
                    // These bytes are good. Do not ask for them again.
                    if batch.len > 0 {
                        self.write(file, batch).await?;
                    }
                    return Err(Error::Stopped);
                }
                Err(error) => return Err(error),
            };
            received = received
                .checked_add(chunk.len() as u64)
                .ok_or(Error::InvalidRange)?;
            if expected.is_some_and(|expected| received > expected) {
                return Err(Error::InvalidRange);
            }
            let taken = match (&self.span, requested) {
                (Some(span), Some(requested)) => span.take(chunk.len(), requested),
                _ => Taken {
                    bytes: chunk.len(),
                    cut: false,
                },
            };
            chunk.truncate(taken.bytes);
            self.engine
                .wait_for_transfer_budget(chunk.len() as u64, stop)
                .await?;
            while !chunk.is_empty() {
                // A single network chunk can span several blocking writes.
                if stop.is_cancelled() {
                    return Err(Error::Stopped);
                }
                batch.push_from(&mut chunk);
                // Keep the last bounded batch until clean EOF validates message framing.
                if batch.is_full() && (!chunk.is_empty() || expected != Some(received)) {
                    batch = self.write(file, batch).await?;
                }
            }
            if taken.cut {
                // Another connection fetches the rest. Leave it unread.
                if batch.len > 0 {
                    self.write(file, batch).await?;
                }
                return Ok(());
            }
            if expected != Some(received) && permits.is_some_and(crate::Permits::should_yield) {
                if batch.len > 0 {
                    self.write(file, batch).await?;
                }
                return Err(Error::Yielded);
            }
        }
        if expected.is_some_and(|expected| received != expected) {
            return Err(Error::IncompleteBody);
        }
        if batch.len > 0 {
            self.write(file, batch).await?;
        }
        Ok(())
    }

    async fn write(&mut self, file: &Arc<StdFile>, mut batch: WriteBatch) -> Result<WriteBatch> {
        let file = Arc::clone(file);
        let bytes = batch.len as u64;
        let write = move || {
            batch.write_all(&mut &*file)?;
            batch.clear();
            Ok(batch)
        };
        batch = if let Some((stage, reserve)) = self.guard {
            let engine = self.engine.clone();
            let stage = stage.to_owned();
            on_disk(move || engine.write_remote(&stage, reserve, bytes, write)).await?
        } else {
            on_disk(write).await?
        };
        self.written += bytes;
        let start = self.span.as_ref().map_or(0, |span| span.start);
        self.engine.report(self.id, Some(start), bytes);
        Ok(batch)
    }
}

struct WriteBatch {
    #[cfg(unix)]
    chunks: Vec<Bytes>,
    #[cfg(not(unix))]
    buffer: ContiguousBuffer,
    len: usize,
}

impl WriteBatch {
    fn new() -> Self {
        Self {
            #[cfg(unix)]
            chunks: Vec::with_capacity(WRITE_BATCH_SLICES),
            #[cfg(not(unix))]
            buffer: ContiguousBuffer::default(),
            len: 0,
        }
    }

    fn push_from(&mut self, input: &mut Bytes) {
        debug_assert!(!self.is_full());
        let len = (WRITE_BATCH_BYTES - self.len).min(input.len());
        let bytes = input.split_to(len);
        #[cfg(unix)]
        self.chunks.push(bytes);
        #[cfg(not(unix))]
        self.buffer.push(bytes);
        self.len += len;
    }

    fn is_full(&self) -> bool {
        if self.len == WRITE_BATCH_BYTES {
            return true;
        }
        #[cfg(unix)]
        return self.chunks.len() == WRITE_BATCH_SLICES;
        #[cfg(not(unix))]
        false
    }

    #[cfg(unix)]
    fn write_all(&self, file: &mut impl Write) -> io::Result<()> {
        use std::io::IoSlice;

        let mut slices = [IoSlice::new(&[]); WRITE_BATCH_SLICES];
        for (slice, chunk) in slices.iter_mut().zip(&self.chunks) {
            *slice = IoSlice::new(chunk);
        }
        let mut remaining = &mut slices[..self.chunks.len()];
        while !remaining.is_empty() {
            match file.write_vectored(remaining) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(written) => IoSlice::advance_slices(&mut remaining, written),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn write_all(&self, file: &mut impl Write) -> io::Result<()> {
        file.write_all(self.buffer.as_slice())
    }

    fn clear(&mut self) {
        #[cfg(unix)]
        self.chunks.clear();
        #[cfg(not(unix))]
        self.buffer.clear();
        self.len = 0;
    }
}

// Windows std file I/O writes only the first slice of a vectored write.
// Keep a single write per batch, even when the network reads are fragmented.
#[cfg(any(not(unix), test))]
#[derive(Default)]
struct ContiguousBuffer {
    scratch: Vec<u8>,
    direct: Option<Bytes>,
}

#[cfg(any(not(unix), test))]
impl ContiguousBuffer {
    fn push(&mut self, bytes: Bytes) {
        if bytes.len() == WRITE_BATCH_BYTES {
            // A full chunk already occupies the entire batch. Move it to the writer.
            debug_assert!(self.scratch.is_empty());
            self.direct = Some(bytes);
        } else {
            // Uneven reads can otherwise double the allocation just short of the limit.
            if self.scratch.is_empty() {
                self.scratch.reserve_exact(WRITE_BATCH_BYTES);
            }
            self.scratch.extend_from_slice(&bytes);
        }
    }

    fn as_slice(&self) -> &[u8] {
        self.direct.as_deref().unwrap_or(&self.scratch)
    }

    fn clear(&mut self) {
        self.direct = None;
        self.scratch.clear();
    }
}

#[test]
fn contiguous_batches_reuse_scratch_and_forward_whole_chunks() {
    let mut buffer = ContiguousBuffer::default();
    let full = Bytes::from(vec![1; WRITE_BATCH_BYTES]);
    let data = full.as_ptr();
    buffer.push(full);
    assert_eq!(buffer.as_slice().as_ptr(), data);
    assert_eq!(buffer.scratch.capacity(), 0);
    buffer.clear();

    buffer.push(Bytes::from(vec![2; WRITE_BATCH_BYTES - 1]));
    let scratch = buffer.scratch.as_ptr();
    buffer.push(Bytes::from_static(&[3]));
    assert_eq!(buffer.as_slice().as_ptr(), scratch);
    assert_eq!(buffer.as_slice().len(), WRITE_BATCH_BYTES);
    assert_eq!(&buffer.as_slice()[WRITE_BATCH_BYTES - 2..], &[2, 3]);
    buffer.clear();

    buffer.push(Bytes::from(vec![4; WRITE_BATCH_BYTES]));
    assert_eq!(buffer.as_slice()[0], 4);
    buffer.clear();
    buffer.push(Bytes::from_static(b"end"));
    assert_eq!(buffer.as_slice(), b"end");
    assert_eq!(buffer.as_slice().as_ptr(), scratch);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::IoSlice;

    #[derive(Default)]
    struct ShortWriter {
        bytes: Vec<u8>,
        interrupted: bool,
    }

    impl Write for ShortWriter {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            unreachable!("the Unix batch should write slices together")
        }

        fn write_vectored(&mut self, slices: &[IoSlice<'_>]) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            let start = self.bytes.len();
            let mut available = 5;
            for slice in slices {
                let take = slice.len().min(available);
                self.bytes.extend_from_slice(&slice[..take]);
                available -= take;
                if available == 0 {
                    break;
                }
            }
            Ok(self.bytes.len() - start)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn vectored_batch_retries_interruption_and_advances_over_short_writes() {
        let mut batch = WriteBatch::new();
        for chunk in [b"abc".as_slice(), b"defghi", b"jklmnop"] {
            batch.push_from(&mut Bytes::from_static(chunk));
        }
        let mut writer = ShortWriter::default();
        batch.write_all(&mut writer).unwrap();
        assert!(writer.interrupted);
        assert_eq!(writer.bytes, b"abcdefghijklmnop");
    }
}
