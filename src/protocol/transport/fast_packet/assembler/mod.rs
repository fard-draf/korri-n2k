//! NMEA 2000 Fast Packet assembler: rebuilds application messages by
//! aggregating the CAN frames of a multi-packet session.
use super::{FAST_PACKET_PGNS, MAX_FAST_PACKET_PAYLOAD};
use crate::protocol::transport::can_id::CanId;

//==================================================================================Constants

/// Sessions in the default pool, one per message in flight (see
/// `FastPacketAssembler` for the key).
const DEFAULT_SESSIONS: usize = 4;

/// Maximum time without addressed message for a fast packet session.
const SESSION_TIMEOUT_MS: u64 = 500;

/// Useful bytes a first frame carries, after the sequence and size header.
const FIRST_FRAME_PAYLOAD: usize = 6;

/// Useful bytes a continuation frame carries, after the sequence header.
const CONTINUATION_PAYLOAD: usize = 7;

/// Frames of a message of `size` bytes, more than `FIRST_FRAME_PAYLOAD`: the first,
/// then seven bytes each, the last one holding what is left. At most 32 (223 bytes).
fn frame_count(size: usize) -> usize {
    1 + (size - FIRST_FRAME_PAYLOAD).div_ceil(CONTINUATION_PAYLOAD)
}

//==================================================================================Enums and Structs
// TODO: pass the completed message as an out-parameter of `process_frame` instead of
// returning it here. The caller would then own the buffer once, outside the receive
// loop, and this enum would drop from 240 bytes to 1.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum ProcessResult {
    /// Frame not recognized as Fast Packet or discarded (invalid sequence,
    /// session pool exhausted, etc.).
    Ignored,
    /// Frame successfully integrated but additional fragments are still missing.
    FragmentConsumed,
    /// All expected fragments were received; the complete message is now available.
    MessageComplete(CompletedMessage),
}

/// Safe container returning a reassembled message without exposing
/// the assembler's internal buffer.
///
/// `#[non_exhaustive]`: only the assembler builds one, and metadata may be added.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompletedMessage {
    /// Reassembled payload.
    pub payload: [u8; MAX_FAST_PACKET_PAYLOAD],
    /// Effective message length (number of valid bytes).
    pub len: usize,
    /// Destination address carried by the identifier of an addressed PGN (PDU1,
    /// such as 126208, 126464 and 126720); `None` for a PDU2 PGN, which has none.
    /// `None` and `Some(255)` (PDU1 sent to the global address) both mean "for
    /// everybody"; compare with your own address only on `Some(address)` below 255.
    pub destination: Option<u8>,
}

/// Possible states for a reassembly session.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum SessionState {
    Inactive,
    InProgress,
}

/// Internal structure tracking the state of a Fast Packet session.
#[derive(Debug, Clone, Copy)]
struct FastPacketSession {
    state: SessionState,
    source_address: u8,
    destination: Option<u8>,
    pgn: u32,
    sequence_id: u8,
    buffer: [u8; MAX_FAST_PACKET_PAYLOAD],
    expected_size: usize,
    /// Bit `n` is set once frame `n` (0 = the first) has been stored.
    received_frames: u32,
    last_seen_ms: u64,
}

impl FastPacketSession {
    /// Create a session in the inactive state.
    const fn new() -> Self {
        Self {
            state: SessionState::Inactive,
            source_address: 0,
            destination: None,
            pgn: 0,
            sequence_id: 0,
            buffer: [0; MAX_FAST_PACKET_PAYLOAD],
            expected_size: 0,
            received_frames: 0,
            last_seen_ms: 0,
        }
    }

    /// Reset the session and make it available again.
    fn reset(&mut self) {
        self.state = SessionState::Inactive;
        self.pgn = 0;
        self.sequence_id = 0;
        self.expected_size = 0;
        self.received_frames = 0;
    }

    fn is_free(&self, now_ms: u64) -> bool {
        self.state == SessionState::Inactive
            || now_ms.saturating_sub(self.last_seen_ms) > SESSION_TIMEOUT_MS
    }

    fn is_expired(&self, now_ms: u64) -> bool {
        self.state == SessionState::InProgress
            && now_ms.saturating_sub(self.last_seen_ms) > SESSION_TIMEOUT_MS
    }
}

/// Main assembler: owns a fixed pool of reusable sessions, `SESSIONS` of them
/// (4 by default; `with_pool` takes another size). Each one holds a 223-byte buffer.
///
/// A session is keyed by `(source address, PGN, destination, sequence ID)`, the
/// destination being the one of the identifier (`None` for a PDU2 PGN). A sender
/// can interleave messages of one PGN, and addressed PGNs (126208, 126464, 126720)
/// it sends to two devices at once stay apart. A first frame with the key of a
/// session already open restarts it. The first frame opens the session; the
/// continuations that follow may arrive in any order, and the message completes
/// when every frame of it has. A repeated frame drops the session.
///
/// Limits: the messages a source aborts, each with a different sequence ID, hold
/// one slot apiece until `SESSION_TIMEOUT_MS` has passed, and a full pool refuses
/// the next one.
#[derive(Debug, Copy, Clone)]
pub struct FastPacketAssembler<const SESSIONS: usize = DEFAULT_SESSIONS> {
    sessions: [FastPacketSession; SESSIONS],
    fast_packet_pgns: &'static [u32],
    expired_sessions: u32,
    pool_exhausted: u32,
    rejected_frames: u32,
    lost_fragments: u32,
    unknown_pgn: u32,
}

impl Default for FastPacketAssembler {
    fn default() -> Self {
        Self::new()
    }
}

impl FastPacketAssembler {
    /// Constructor for a node: the Fast Packet PGNs of its manifest.
    ///
    /// A gateway wants `with_pgns`.
    pub const fn new() -> Self {
        Self::with_pgns(FAST_PACKET_PGNS)
    }

    /// Constructor for a gateway: an ascending table of your choosing.
    ///
    /// `FAST_PACKET_PGNS_ALL` holds every Fast Packet canboat declares, 182 against
    /// the 152 of `full-pgns`. Extend it for proprietary PGNs.
    pub const fn with_pgns(pgns: &'static [u32]) -> Self {
        Self::with_pool(pgns)
    }
}

impl<const SESSIONS: usize> FastPacketAssembler<SESSIONS> {
    /// Like `with_pgns`, with a pool of `SESSIONS` sessions instead of 4:
    /// `FastPacketAssembler::<8>::with_pool(table)`. A full pool still refuses
    /// the next message; it evicts nothing.
    pub const fn with_pool(pgns: &'static [u32]) -> Self {
        Self {
            sessions: [FastPacketSession::new(); SESSIONS],
            fast_packet_pgns: pgns,
            expired_sessions: 0,
            pool_exhausted: 0,
            rejected_frames: 0,
            lost_fragments: 0,
            unknown_pgn: 0,
        }
    }

    /// Returns true when this assembler's table lists the PGN as Fast Packet.
    ///
    /// Branch on this, not on `Ignored`, which cannot tell a single frame from a
    /// lost fragment.
    pub fn handles(&self, pgn: u32) -> bool {
        self.fast_packet_pgns.binary_search(&pgn).is_ok()
    }

    //==================================================================================Diagnostics
    //
    // All counters are cumulative and never reset. `rejected_frames` and
    // `unknown_pgn` say the assembler was handed traffic it does not deal with; the
    // other three say a message was lost and should stay at zero on a healthy bus.

    /// Incomplete sessions reclaimed after going `SESSION_TIMEOUT_MS` without a
    /// new fragment. Each one is a message that will never be delivered.
    pub fn expired_sessions(&self) -> u32 {
        self.expired_sessions
    }

    /// Messages refused because every session slot was already in use.
    pub fn pool_exhausted(&self) -> u32 {
        self.pool_exhausted
    }

    /// Frames this assembler cannot take for Fast Packet: a first frame announcing
    /// a size of zero or one above `MAX_FAST_PACKET_PAYLOAD`, or carrying fewer
    /// bytes than it announces (its DLC is shorter than `2 + min(size, 6)`), and a
    /// frame of no bytes or of more than eight. Not a loss: no Fast Packet can
    /// look like that, so the frame is not one this assembler handles.
    pub fn rejected_frames(&self) -> u32 {
        self.rejected_frames
    }

    /// Continuation frames dropped because their index was already stored (a
    /// duplicate) or past the frames the first frame announced, because they
    /// belonged to no live session (never opened, or expired), or because they
    /// carried fewer bytes than their slice of the message (its DLC is shorter
    /// than `1 + min(bytes of that frame, 7)`). A duplicate, an impossible index or
    /// a short frame also drops the session it hit. A continuation that skips ahead
    /// is not a loss: it is kept, and a frame that never comes shows as
    /// `expired_sessions`. Each one leaves a message incomplete.
    pub fn lost_fragments(&self) -> u32 {
        self.lost_fragments
    }

    /// Frames whose PGN is absent from this assembler's table. Stays at zero for a
    /// caller that pre-filters with `handles`, so it counts an integration mistake
    /// rather than a bus fault.
    pub fn unknown_pgn(&self) -> u32 {
        self.unknown_pgn
    }

    //==================================================================================Process Functions
    /// Process a CAN frame that may belong to a Fast Packet session.
    ///
    /// * `id` – identifier of the received frame: its PGN, source address and
    ///   destination (the session key, with the sequence ID)
    /// * `data` – the bytes the frame carries, as many as its DLC says, no more
    ///   (`&frame.data[..frame.len]`). Do not pad: the length is how a frame that
    ///   lost its tail is told from a short last frame.
    ///
    /// A first frame must carry `2 + min(size, 6)` bytes, a continuation
    /// `1 + min(bytes of its slice, 7)`: a shorter one is refused, never completed with
    /// bytes that did not arrive. A last frame of DLC below 8 is fine when it
    /// holds exactly what is left.
    ///
    /// Returns a `ProcessResult` indicating whether the frame was ignored,
    /// consumed, or completed the message. A PGN outside the table is ignored.
    pub fn process_frame(&mut self, now_ms: u64, id: CanId, data: &[u8]) -> ProcessResult {
        let pgn = id.pgn();
        let source_address = id.source_address();
        let destination = id.destination();
        if !self.handles(pgn) {
            self.unknown_pgn += 1;
            return ProcessResult::Ignored;
        }

        // A classic CAN frame carries 0 to 8 bytes, and a Fast Packet frame at least
        // its header byte.
        if data.is_empty() || data.len() > 8 {
            self.rejected_frames += 1;
            return ProcessResult::Ignored;
        }

        let frame_index = data[0] & 0x1F;
        let sequence_id = (data[0] >> 5) & 0x07;

        if frame_index == 0 {
            // First frame: carries the total expected size, then up to six bytes.
            let expected_size = data.get(1).copied().unwrap_or(0) as usize;

            if !(1..=MAX_FAST_PACKET_PAYLOAD).contains(&expected_size)
                || data.len() < 2 + expected_size.min(FIRST_FRAME_PAYLOAD)
            {
                self.rejected_frames += 1;
                return ProcessResult::Ignored;
            }

            // A payload of six bytes or less rides entirely in this frame, so there
            // is no continuation to wait for. Deliver it without taking a slot
            // from the session pool: canboat declares such Fast Packets (130824
            // announces two bytes) and a live bus sends them at rate. It still
            // replaces a message of the same key left open: the sender started
            // over, so the continuations of the old one must find nothing.
            if expected_size <= FIRST_FRAME_PAYLOAD {
                if let Some(stale) = self.sessions.iter_mut().find(|s| {
                    s.state == SessionState::InProgress
                        && s.source_address == source_address
                        && s.destination == destination
                        && s.pgn == pgn
                        && s.sequence_id == sequence_id
                }) {
                    if stale.is_expired(now_ms) {
                        self.expired_sessions += 1;
                    }
                    stale.reset();
                }
                let mut payload = [0; MAX_FAST_PACKET_PAYLOAD];
                payload[..expected_size].copy_from_slice(&data[2..2 + expected_size]);
                return ProcessResult::MessageComplete(CompletedMessage {
                    payload,
                    len: expected_size,
                    destination,
                });
            }

            // A first frame with the key of a session already open restarts that
            // session: the sender started the message over, or sent it twice.
            let session_index = self
                .sessions
                .iter()
                .position(|s| {
                    s.state == SessionState::InProgress
                        && s.source_address == source_address
                        && s.destination == destination
                        && s.pgn == pgn
                        && s.sequence_id == sequence_id
                })
                .or_else(|| {
                    self.sessions
                        .iter()
                        .position(|s| s.source_address == source_address && s.is_free(now_ms))
                })
                .or_else(|| self.sessions.iter().position(|s| s.is_free(now_ms)));

            if let Some(index) = session_index {
                let session = &mut self.sessions[index];
                if session.state == SessionState::InProgress && session.is_free(now_ms) {
                    self.expired_sessions += 1;
                }

                // Initialize the session.
                session.state = SessionState::InProgress;
                session.source_address = source_address;
                session.destination = destination;
                session.expected_size = expected_size;
                session.sequence_id = sequence_id;
                session.pgn = pgn;
                session.last_seen_ms = now_ms;

                session.buffer[0..FIRST_FRAME_PAYLOAD]
                    .copy_from_slice(&data[2..2 + FIRST_FRAME_PAYLOAD]);
                session.received_frames = 1;

                return ProcessResult::FragmentConsumed;
            } else {
                self.pool_exhausted += 1;
                return ProcessResult::Ignored;
            }
        } else {
            // Continuation frame.
            if let Some(session) = self.sessions.iter_mut().find(|s| {
                s.state == SessionState::InProgress
                    && s.pgn == pgn
                    && s.source_address == source_address
                    && s.destination == destination
                    && s.sequence_id == sequence_id
                    && !s.is_expired(now_ms)
            }) {
                // The first frame fixed the frame count: an index past it, or one
                // already stored (a duplicate), cannot belong to this message.
                let frame = frame_index as usize;
                let frames = frame_count(session.expected_size);
                if frame >= frames || session.received_frames & (1 << frame) != 0 {
                    session.reset();
                    self.lost_fragments += 1;
                    return ProcessResult::Ignored;
                }

                let offset = FIRST_FRAME_PAYLOAD + CONTINUATION_PAYLOAD * (frame - 1);
                let copy_len = (session.expected_size - offset).min(CONTINUATION_PAYLOAD);

                if data.len() < 1 + copy_len {
                    session.reset();
                    self.lost_fragments += 1;
                    return ProcessResult::Ignored;
                }

                session.buffer[offset..offset + copy_len].copy_from_slice(&data[1..1 + copy_len]);
                session.received_frames |= 1 << frame;
                session.last_seen_ms = now_ms;

                if session.received_frames == u32::MAX >> (32 - frames) {
                    // Copy the complete message into a dedicated return structure.
                    let mut payload_buffer = [0; MAX_FAST_PACKET_PAYLOAD];
                    let payload_len = session.expected_size;
                    payload_buffer[..payload_len].copy_from_slice(&session.buffer[..payload_len]);

                    let completed_message = CompletedMessage {
                        payload: payload_buffer,
                        len: payload_len,
                        destination: session.destination,
                    };

                    // Release the session for future messages.
                    session.reset();

                    return ProcessResult::MessageComplete(completed_message);
                } else {
                    return ProcessResult::FragmentConsumed;
                }
            }
        }

        self.lost_fragments += 1;
        ProcessResult::Ignored
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
