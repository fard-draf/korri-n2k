//! CAN frame generator for Fast Packet messages. Automatically builds the required
//! frame sequence (single or multi-packet) from an application payload.
use crate::error::CanIdBuildError;
use crate::protocol::transport::can_frame::CanFrame;
use crate::protocol::transport::can_id::CanId;
use crate::protocol::transport::fast_packet::{FAST_PACKET_PGNS_ALL, MAX_FAST_PACKET_PAYLOAD};
#[cfg(target_has_atomic = "8")]
use core::sync::atomic::{AtomicU8, Ordering};

#[cfg(target_has_atomic = "8")]
static GLOBAL_SEQUENCE_ID: AtomicU8 = AtomicU8::new(0);

#[cfg(not(target_has_atomic = "8"))]
// Warning: this branch is only safe when the caller guarantees exclusive access
// (single-thread execution or interrupts disabled during construction). On MCUs without
// atomics, wrap the call in a critical section if multiple contexts can emit concurrently.
static mut GLOBAL_SEQUENCE_ID: u8 = 0;

fn next_sequence_id() -> u8 {
    #[cfg(target_has_atomic = "8")]
    {
        GLOBAL_SEQUENCE_ID
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |prev| {
                Some((prev + 1) & 0x07)
            })
            .unwrap()
            & 0x07
    }

    #[cfg(not(target_has_atomic = "8"))]
    unsafe {
        let current = GLOBAL_SEQUENCE_ID & 0x07;
        GLOBAL_SEQUENCE_ID = (current + 1) & 0x07;
        current
    }
}

#[derive(Debug)]
/// Shared parameters for all frames composing a Fast Packet message.
pub struct FastPacketBuilder<'a> {
    pgn: u32,
    source_address: u8,
    destination: Option<u8>,
    priority: u8,
    payload: &'a [u8],
    sequence_id: u8,
    /// Fast Packet framing: any listed Fast Packet PGN, or a payload over 8 bytes.
    fast: bool,
}

/// Lazy iterator returning frames one by one as they are encoded.
pub struct FrameIterator<'a> {
    payload: &'a [u8],
    cursor: Option<Result<FrameCursor, CanIdBuildError>>,
}

impl Iterator for FrameIterator<'_> {
    type Item = Result<CanFrame, CanIdBuildError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Ok(cursor) = self.cursor.as_mut()? {
            return cursor.next(self.payload).map(Ok);
        }
        // Report a bad payload or identifier just once.
        self.cursor.take().and_then(Result::err).map(Err)
    }
}

/// The framing state borrows nothing; the runner can own the command buffer.
/// Each call uses the same payload slice that was checked by the builder.
pub(crate) struct FrameCursor {
    id: CanId,
    sequence_id: u8,
    fast: bool,
    frame_index: u8,
    bytes_sent: usize,
}

impl FrameCursor {
    pub(crate) fn has_remaining(&self, len: usize) -> bool {
        self.bytes_sent < len
    }

    pub(crate) fn next(&mut self, payload: &[u8]) -> Option<CanFrame> {
        if !self.has_remaining(payload.len()) {
            return None;
        }

        let id = self.id;
        let mut data = [0xFF; 8];
        // Not a Fast Packet PGN and ≤ 8 bytes: single-frame message.
        if !self.fast {
            let len = payload.len();
            data[..len].copy_from_slice(payload);
            self.bytes_sent = len;
            return Some(CanFrame { id, data, len });
        }

        data[0] = (self.sequence_id << 5) | self.frame_index;
        let start = if self.frame_index == 0 {
            data[1] = payload.len() as u8;
            2
        } else {
            1
        };
        let count = (8 - start).min(payload.len() - self.bytes_sent);
        data[start..start + count].copy_from_slice(&payload[self.bytes_sent..][..count]);
        self.bytes_sent += count;
        self.frame_index += 1;

        // Every Fast Packet frame has DLC 8, including padding on the last.
        Some(CanFrame { id, data, len: 8 })
    }
}

impl<'a> FastPacketBuilder<'a> {
    /// Create a Fast Packet encoder (or single-frame builder).
    ///
    /// Fast Packet framing applies when `pgn` is a listed Fast Packet PGN, whatever the
    /// payload length, or when the payload exceeds 8 bytes. Any other payload of up to
    /// 8 bytes is a single raw frame.
    ///
    /// # Concurrency
    /// On platforms without 8-bit atomics, the sequence identifier relies on a `static mut`.
    /// Callers must ensure no concurrent Fast Packet builder runs at the same time (disable
    /// interrupts or enter a critical section).
    pub fn new(pgn: u32, source_address: u8, destination: Option<u8>, payload: &'a [u8]) -> Self {
        Self {
            pgn,
            source_address,
            priority: 6,
            destination,
            payload,
            sequence_id: next_sequence_id(),
            fast: FAST_PACKET_PGNS_ALL.binary_search(&pgn).is_ok() || payload.len() > 8,
        }
    }

    /// Override the 3-bit Fast Packet sequence identifier.
    ///
    /// # Recommended usage
    /// Testing, replaying captured traffic, or controlled playback scenarios.
    /// In production let `FastPacketBuilder::new` handle auto-increment to avoid collisions.
    pub fn with_sequence_id(mut self, sequence_id: u8) -> Self {
        self.sequence_id = sequence_id & 0x07;
        self
    }

    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority & 0x07;
        self
    }

    /// Start the iteration; each call to `next` yields the next frame.
    pub fn build(self) -> FrameIterator<'a> {
        FrameIterator {
            payload: self.payload,
            cursor: Some(self.into_cursor()),
        }
    }

    pub(crate) fn into_cursor(self) -> Result<FrameCursor, CanIdBuildError> {
        if self.payload.is_empty() {
            return Err(CanIdBuildError::EmptyPayload);
        }
        let mut id = CanId::builder(self.pgn, self.source_address).with_priority(self.priority);
        if let Some(destination) = self.destination {
            id = id.to_destination(destination);
        }
        let id = id.build()?;
        if self.payload.len() > MAX_FAST_PACKET_PAYLOAD {
            return Err(CanIdBuildError::InvalidData);
        }
        Ok(FrameCursor {
            id,
            sequence_id: self.sequence_id,
            fast: self.fast,
            frame_index: 0,
            bytes_sent: 0,
        })
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
