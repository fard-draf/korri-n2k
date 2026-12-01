//! Fast Packet reassembly tests covering sequencing, sessions, and concurrency.
// ASSEMBLER
use super::super::FAST_PACKET_PGNS_ALL;
use super::*;

// Helper to make test assertions easier to read
impl PartialEq for ProcessResult {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ProcessResult::Ignored, ProcessResult::Ignored) => true,
            (ProcessResult::FragmentConsumed, ProcessResult::FragmentConsumed) => true,
            (ProcessResult::MessageComplete(a), ProcessResult::MessageComplete(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for ProcessResult {}

/// Priority 6 identifier of `pgn` sent by `source`. The PGNs of these tests are PDU2: no destination.
fn can_id(pgn: u32, source: u8) -> CanId {
    CanId((6 << 26) | (pgn << 8) | source as u32)
}

/// Priority 6 identifier of the PDU1 `pgn` sent by `source` to `destination`.
fn can_id_to(pgn: u32, source: u8, destination: u8) -> CanId {
    CanId((6 << 26) | ((pgn | destination as u32) << 8) | source as u32)
}

#[test]
/// Rebuild a complete message from three valid fragments.
fn test_full_fast_packet_reassembly() {
    let mut assembler = FastPacketAssembler::new();
    let source_address = 42;
    let fake_timer_ms: u64 = 40;
    let pgn = 129540;
    // --- Frame 1 (start) ---
    // Total length = 15 bytes
    // Data: 6 bytes
    let frame0: [u8; 8] = [0b000_00000, 15, 1, 2, 3, 4, 5, 6];
    let result = assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame0);
    assert_eq!(result, ProcessResult::FragmentConsumed);

    // --- Frame 2 (continuation) ---
    // Data: 7 bytes
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 11, 12, 13];
    let result = assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame1);
    assert_eq!(result, ProcessResult::FragmentConsumed);
    // --- Frame 3 (final) ---
    // Data: 2 bytes (remaining bytes are padding)
    let frame2: [u8; 8] = [0b000_00010, 14, 15, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let result = assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame2);

    // --- Verification ---
    let mut expected_payload_array = [0; MAX_FAST_PACKET_PAYLOAD];
    let expected_data: [u8; 15] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    expected_payload_array[..15].copy_from_slice(&expected_data);

    let expected_message = CompletedMessage {
        payload: expected_payload_array,
        len: 15,
        destination: None,
    };

    assert_eq!(result, ProcessResult::MessageComplete(expected_message));
}

#[test]
/// A continuation that skips ahead is kept: the missing one may still come.
fn test_out_of_sequence_packet() {
    let mut assembler = FastPacketAssembler::new();
    let source_address = 10;
    let fake_timer_ms: u64 = 10;
    let pgn = 129540;

    let frame0: [u8; 8] = [0b000_00000, 15, 1, 2, 3, 4, 5, 6];
    assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame0);
    // Send frame index 2 before frame index 1
    let frame2: [u8; 8] = [0b000_00010, 14, 15, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let result = assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame2);
    assert_eq!(result, ProcessResult::FragmentConsumed);
    assert_eq!(assembler.sessions[0].state, SessionState::InProgress);
    // Frame index 1 completes the message.
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 11, 12, 13];
    let result = assembler.process_frame(fake_timer_ms, can_id(pgn, source_address), &frame1);
    assert_eq!(
        result,
        completed(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15])
    );
}

#[test]
/// Handles two concurrent sessions without collision.
fn test_multiple_concurrent_sessions() {
    let mut assembler = FastPacketAssembler::new();
    let source_a = 10;
    let source_b = 20;
    let fake_timer_ms: u64 = 10;
    let pgn = 129540;
    // Start message A
    let frame_a0: [u8; 8] = [0, 10, 1, 2, 3, 4, 5, 6];
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source_a), &frame_a0),
        ProcessResult::FragmentConsumed
    );
    // Start message B
    let frame_b0: [u8; 8] = [0, 9, 100, 101, 102, 103, 104, 105];
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source_b), &frame_b0),
        ProcessResult::FragmentConsumed
    );
    // Finish message A
    let frame_a1: [u8; 8] = [1, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    let mut payload_a = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_a[..10].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let expected_a = CompletedMessage {
        payload: payload_a,
        len: 10,
        destination: None,
    };
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source_a), &frame_a1),
        ProcessResult::MessageComplete(expected_a)
    );
    // Finish message B
    let frame_b1: [u8; 8] = [1, 106, 107, 108, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut payload_b = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_b[..9].copy_from_slice(&[100, 101, 102, 103, 104, 105, 106, 107, 108]);
    let expected_b = CompletedMessage {
        payload: payload_b,
        len: 9,
        destination: None,
    };
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source_b), &frame_b1),
        ProcessResult::MessageComplete(expected_b)
    );
}

#[test]
/// Two Fast Packet streams from the same source but different sequence IDs must not interfere.
fn test_interleaved_sequences_same_source() {
    // Explicit table: this test is about sequencing, not about the manifest.
    let pgn = 129740;
    let mut assembler = FastPacketAssembler::with_pgns(&[129740]);
    let source = 7;
    let fake_timer_ms: u64 = 10;

    // Message A: sequence 1 (upper bits = 0b001)
    let frame_a0: [u8; 8] = [0b001_00000, 10, 1, 2, 3, 4, 5, 6];
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source), &frame_a0),
        ProcessResult::FragmentConsumed
    );

    // Message B: sequence 2 (upper bits = 0b010)
    let frame_b0: [u8; 8] = [0b010_00000, 9, 21, 22, 23, 24, 25, 26];
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source), &frame_b0),
        ProcessResult::FragmentConsumed
    );

    // Continue message B (completed before A)
    let frame_b1: [u8; 8] = [0b010_00001, 27, 28, 29, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut payload_b = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_b[..9].copy_from_slice(&[21, 22, 23, 24, 25, 26, 27, 28, 29]);
    let expected_b = CompletedMessage {
        payload: payload_b,
        len: 9,
        destination: None,
    };
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source), &frame_b1),
        ProcessResult::MessageComplete(expected_b)
    );

    // Continue message A
    let frame_a1: [u8; 8] = [0b001_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    let mut payload_a = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_a[..10].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let expected_a = CompletedMessage {
        payload: payload_a,
        len: 10,
        destination: None,
    };
    assert_eq!(
        assembler.process_frame(fake_timer_ms, can_id(pgn, source), &frame_a1),
        ProcessResult::MessageComplete(expected_a)
    );
}

//==================================================================================Session timeout

#[test]
/// A session must survive a long uptime: the timeout compares elapsed time,
/// not the absolute clock. Regression test for `last_seen_ms` left at zero,
/// which made every session look expired past `SESSION_TIMEOUT_MS` of uptime.
fn test_reassembly_unaffected_by_uptime() {
    let pgn = 129540;
    let source = 42;

    for now_ms in [0, 400, SESSION_TIMEOUT_MS + 1, 60_000, 3_600_000] {
        let mut assembler = FastPacketAssembler::new();

        let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];
        assert_eq!(
            assembler.process_frame(now_ms, can_id(pgn, source), &frame0),
            ProcessResult::FragmentConsumed,
            "first frame refused at now_ms={now_ms}"
        );

        let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
        let mut payload = [0; MAX_FAST_PACKET_PAYLOAD];
        payload[..10].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

        assert_eq!(
            assembler.process_frame(now_ms, can_id(pgn, source), &frame1),
            ProcessResult::MessageComplete(CompletedMessage {
                payload,
                len: 10,
                destination: None
            }),
            "message not reassembled at now_ms={now_ms}"
        );
    }
}

#[test]
/// A fragment arriving past the timeout is dropped: the sender went silent and
/// the partial message must not be completed with stale data.
fn test_session_expires_after_timeout() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let source = 42;
    let start = 1_000;

    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];
    assembler.process_frame(start, can_id(pgn, source), &frame0);

    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    assert_eq!(
        assembler.process_frame(start + SESSION_TIMEOUT_MS + 1, can_id(pgn, source), &frame1),
        ProcessResult::Ignored
    );
}

#[test]
/// A fragment arriving exactly on the timeout boundary is still accepted.
fn test_session_survives_up_to_timeout() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let source = 42;
    let start = 1_000;

    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];
    assembler.process_frame(start, can_id(pgn, source), &frame0);

    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    assert!(matches!(
        assembler.process_frame(start + SESSION_TIMEOUT_MS, can_id(pgn, source), &frame1),
        ProcessResult::MessageComplete(_)
    ));
}

#[test]
/// Each fragment refreshes the deadline, so a slow message completes even when
/// its total duration exceeds the timeout. Only silence between two fragments
/// kills a session.
fn test_timeout_is_refreshed_by_each_fragment() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let source = 42;
    let step = SESSION_TIMEOUT_MS - 100;

    let frame0: [u8; 8] = [0b000_00000, 15, 1, 2, 3, 4, 5, 6];
    assembler.process_frame(0, can_id(pgn, source), &frame0);

    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 11, 12, 13];
    assert_eq!(
        assembler.process_frame(step, can_id(pgn, source), &frame1),
        ProcessResult::FragmentConsumed
    );

    // Total elapsed time is now above the timeout, but no single gap was.
    let frame2: [u8; 8] = [0b000_00010, 14, 15, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    assert!(2 * step > SESSION_TIMEOUT_MS);
    assert!(matches!(
        assembler.process_frame(2 * step, can_id(pgn, source), &frame2),
        ProcessResult::MessageComplete(_)
    ));
}

//==================================================================================Session pool

#[test]
/// An expired session releases its slot to a new sender, and the loss is counted.
fn test_expired_session_slot_is_reused_and_counted() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let frame0: [u8; 8] = [0b000_00000, 15, 1, 2, 3, 4, 5, 6];

    for source in 0..DEFAULT_SESSIONS as u8 {
        assembler.process_frame(0, can_id(pgn, source), &frame0);
    }
    assert_eq!(assembler.expired_sessions(), 0);

    // Every session is now stale; a new sender must still be served.
    let latecomer = DEFAULT_SESSIONS as u8 + 10;
    assert_eq!(
        assembler.process_frame(SESSION_TIMEOUT_MS + 1, can_id(pgn, latecomer), &frame0),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.expired_sessions(),
        1,
        "reclaiming a live session must be counted as a lost message"
    );
}

#[test]
/// A full pool of fresh sessions refuses a new sender rather than destroying
/// a message in flight.
fn test_pool_exhaustion_preserves_active_sessions() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let now = 100;
    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];

    for source in 0..DEFAULT_SESSIONS as u8 {
        assembler.process_frame(now, can_id(pgn, source), &frame0);
    }

    let latecomer = DEFAULT_SESSIONS as u8 + 10;
    assert_eq!(
        assembler.process_frame(now, can_id(pgn, latecomer), &frame0),
        ProcessResult::Ignored
    );
    assert_eq!(
        assembler.expired_sessions(),
        0,
        "no live session was reclaimed, so nothing was stolen"
    );
    assert_eq!(
        assembler.pool_exhausted(),
        1,
        "a message refused for lack of a slot must be counted, never silent"
    );

    // The sessions already in flight must be intact.
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    for source in 0..DEFAULT_SESSIONS as u8 {
        assert!(
            matches!(
                assembler.process_frame(now, can_id(pgn, source), &frame1),
                ProcessResult::MessageComplete(_)
            ),
            "session of source {source} was disturbed by the refused sender"
        );
    }
}

//==================================================================================PGN keying

#[test]
/// Two Fast Packet streams from the same source sharing a sequence ID but
/// carrying different PGNs must not be merged.
fn test_same_source_same_sequence_different_pgn() {
    let mut assembler = FastPacketAssembler::new();
    let source = 7;
    let now = 10;
    let (pgn_a, pgn_b) = (129540, 129029);

    let a0: [u8; 8] = [0b001_00000, 10, 1, 2, 3, 4, 5, 6];
    let b0: [u8; 8] = [0b001_00000, 9, 21, 22, 23, 24, 25, 26];
    assert_eq!(
        assembler.process_frame(now, can_id(pgn_a, source), &a0),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(now, can_id(pgn_b, source), &b0),
        ProcessResult::FragmentConsumed
    );

    let a1: [u8; 8] = [0b001_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];
    let mut payload_a = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_a[..10].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(
        assembler.process_frame(now, can_id(pgn_a, source), &a1),
        ProcessResult::MessageComplete(CompletedMessage {
            payload: payload_a,
            len: 10,
            destination: None
        })
    );

    let b1: [u8; 8] = [0b001_00001, 27, 28, 29, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut payload_b = [0; MAX_FAST_PACKET_PAYLOAD];
    payload_b[..9].copy_from_slice(&[21, 22, 23, 24, 25, 26, 27, 28, 29]);
    assert_eq!(
        assembler.process_frame(now, can_id(pgn_b, source), &b1),
        ProcessResult::MessageComplete(CompletedMessage {
            payload: payload_b,
            len: 9,
            destination: None
        })
    );
}

#[test]
/// Refusals pile up in the counter, and a message accepted on a free slot must
/// not be counted as a refusal.
fn test_pool_exhaustion_counter_tracks_every_refusal() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let now = 100;
    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];

    for source in 0..DEFAULT_SESSIONS as u8 {
        assembler.process_frame(now, can_id(pgn, source), &frame0);
    }
    assert_eq!(
        assembler.pool_exhausted(),
        0,
        "a fitting message is not a refusal"
    );

    for extra in 0..3u8 {
        assembler.process_frame(now, can_id(pgn, 100 + extra), &frame0);
    }
    assert_eq!(assembler.pool_exhausted(), 3);
}

//==================================================================================Diagnostic counters

#[test]
/// A first frame announcing a size no Fast Packet can carry is not a loss: it is
/// traffic the assembler does not handle. It must never be mixed with the
/// counters that report dropped data.
fn test_rejected_frames_is_not_a_loss() {
    // Explicit table: this test is about the announced size, not about the manifest.
    let pgn = 130824;
    let mut assembler = FastPacketAssembler::with_pgns(&[130824]);
    let source = 12;

    // A message of no bytes at all.
    let empty: [u8; 8] = [0b000_00000, 0, 1, 2, 3, 4, 5, 6];
    // Announced size above the payload buffer.
    let too_long: [u8; 8] = [0b000_00000, 255, 1, 2, 3, 4, 5, 6];

    for frame in [&empty, &too_long] {
        assert_eq!(
            assembler.process_frame(100, can_id(pgn, source), frame),
            ProcessResult::Ignored
        );
    }

    assert_eq!(assembler.rejected_frames(), 2);
    assert_eq!(
        assembler.lost_fragments(),
        0,
        "an unhandled frame must not be reported as lost data"
    );
    assert_eq!(assembler.expired_sessions(), 0);
    assert_eq!(assembler.pool_exhausted(), 0);
    assert_eq!(
        assembler.unknown_pgn(),
        0,
        "the PGN is in the table, only its announced size is wrong"
    );
}

#[test]
/// A repeated or impossible continuation index loses the message being assembled.
fn test_lost_fragments_counts_duplicates_and_impossible_indexes() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let source = 42;
    let id = can_id(pgn, source);

    // 15 bytes: frames 0, 1 and 2.
    let frame0: [u8; 8] = [0b000_00000, 15, 1, 2, 3, 4, 5, 6];
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 11, 12, 13];
    assembler.process_frame(100, id, &frame0);
    assembler.process_frame(100, id, &frame1);
    assert_eq!(
        assembler.process_frame(100, id, &frame1),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);

    assembler.process_frame(100, id, &frame0);
    let frame3: [u8; 8] = [0b000_00011, 14, 15, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(
        assembler.process_frame(100, id, &frame3),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 2);
    assert_eq!(assembler.rejected_frames(), 0);
}

#[test]
/// A continuation frame with no live session behind it is a lost fragment,
/// whether the session expired or never existed.
fn test_lost_fragments_counts_orphan_continuation() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;
    let source = 42;
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];

    // No session was ever opened for this source.
    assert_eq!(
        assembler.process_frame(100, can_id(pgn, source), &frame1),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);

    // A session that timed out no longer accepts its own fragments.
    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];
    assembler.process_frame(200, can_id(pgn, source), &frame0);
    assert_eq!(
        assembler.process_frame(200 + SESSION_TIMEOUT_MS + 1, can_id(pgn, source), &frame1),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 2);
}

#[test]
/// A clean exchange must leave every counter at zero.
fn test_counters_stay_zero_on_healthy_traffic() {
    let mut assembler = FastPacketAssembler::new();
    let pgn = 129540;

    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];
    let frame1: [u8; 8] = [0b000_00001, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF];

    for source in 0..DEFAULT_SESSIONS as u8 {
        assembler.process_frame(100, can_id(pgn, source), &frame0);
        assert!(matches!(
            assembler.process_frame(150, can_id(pgn, source), &frame1),
            ProcessResult::MessageComplete(_)
        ));
    }

    assert_eq!(assembler.expired_sessions(), 0);
    assert_eq!(assembler.pool_exhausted(), 0);
    assert_eq!(assembler.rejected_frames(), 0);
    assert_eq!(assembler.lost_fragments(), 0);
}

//==================================================================================PGN Table

#[test]
/// The generated table must be sorted and deduplicated: `handles` binary-searches it.
fn test_generated_table_is_sorted_and_deduplicated() {
    assert!(
        FAST_PACKET_PGNS_ALL.windows(2).all(|w| w[0] < w[1]),
        "the codegen must emit a strictly ascending table"
    );
    assert!(FAST_PACKET_PGNS_ALL.contains(&129029));
    // Polymorphic PGN: four canboat variants, one entry.
    assert!(FAST_PACKET_PGNS_ALL.contains(&130821));
    // Single-frame PGN at 10 Hz, the traffic that used to starve the session pool.
    assert!(!FAST_PACKET_PGNS_ALL.contains(&127250));
}

#[test]
/// A single-frame PGN whose payload mimics a first fragment must not open a session.
fn test_single_frame_pgn_mimicking_a_first_fragment_is_ignored() {
    let mut assembler = FastPacketAssembler::new();

    // 127250 heading: `data[0] & 0x1F == 0` and `data[1]` inside 8..=223, so every
    // check but the PGN table reads this as the first frame of a Fast Packet.
    let heading: [u8; 8] = [0x00, 0x2C, 0x01, 0x00, 0x00, 0x00, 0x00, 0xFC];

    assert!(!assembler.handles(127250));
    assert_eq!(
        assembler.process_frame(100, can_id(127250, 35), &heading),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.unknown_pgn(), 1);
    assert_eq!(assembler.rejected_frames(), 0);
    assert_eq!(assembler.lost_fragments(), 0);
}

#[test]
/// An empty table ignores every frame, and `handles` says so before the call.
fn test_empty_table_ignores_everything() {
    let mut assembler = FastPacketAssembler::with_pgns(&[]);
    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];

    for pgn in [129540, 129029, 127250] {
        assert!(!assembler.handles(pgn));
        assert_eq!(
            assembler.process_frame(100, can_id(pgn, 1), &frame0),
            ProcessResult::Ignored
        );
    }
    assert_eq!(assembler.unknown_pgn(), 3);
}

//==================================================================================Short payloads

#[test]
/// A payload of six bytes or less is complete on its first frame: there is no
/// continuation to wait for. 130824 announces two bytes and sends nothing else.
fn test_payload_fitting_in_the_first_frame_completes_at_once() {
    let mut assembler = FastPacketAssembler::with_pgns(&[130824]);

    for size in 1..=FIRST_FRAME_PAYLOAD {
        let mut frame = [0u8; 8];
        frame[1] = size as u8;
        frame[2..].copy_from_slice(&[11, 22, 33, 44, 55, 66]);

        let mut expected = [0; MAX_FAST_PACKET_PAYLOAD];
        expected[..size].copy_from_slice(&[11, 22, 33, 44, 55, 66][..size]);

        assert_eq!(
            assembler.process_frame(100, can_id(130824, 9), &frame),
            ProcessResult::MessageComplete(CompletedMessage {
                payload: expected,
                len: size,
                destination: None,
            }),
            "a {size}-byte payload must be delivered on its first frame"
        );
    }

    // No session was ever opened, so the pool stayed untouched.
    assert!(assembler
        .sessions
        .iter()
        .all(|s| s.state == SessionState::Inactive));
    assert_eq!(assembler.rejected_frames(), 0);
    assert_eq!(assembler.lost_fragments(), 0);
}

#[test]
/// A seven-byte payload needs a second frame: one byte does not fit in the first.
/// canboat declares 130817 as Fast Packet with a length of seven.
fn test_seven_byte_payload_completes_on_the_second_frame() {
    let mut assembler = FastPacketAssembler::with_pgns(&[130817]);

    let frame0: [u8; 8] = [0b000_00000, 7, 1, 2, 3, 4, 5, 6];
    assert_eq!(
        assembler.process_frame(100, can_id(130817, 9), &frame0),
        ProcessResult::FragmentConsumed
    );

    let frame1: [u8; 8] = [0b000_00001, 7, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let mut expected = [0; MAX_FAST_PACKET_PAYLOAD];
    expected[..7].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(
        assembler.process_frame(100, can_id(130817, 9), &frame1),
        ProcessResult::MessageComplete(CompletedMessage {
            payload: expected,
            len: 7,
            destination: None,
        })
    );
    assert_eq!(assembler.rejected_frames(), 0);
}

#[test]
/// Only a size no Fast Packet can carry is rejected: zero, or past the buffer.
fn test_only_impossible_sizes_are_rejected() {
    let mut assembler = FastPacketAssembler::with_pgns(&[130824]);

    for size in [0u8, (MAX_FAST_PACKET_PAYLOAD + 1) as u8, 255] {
        let mut frame = [0u8; 8];
        frame[1] = size;
        assert_eq!(
            assembler.process_frame(100, can_id(130824, 9), &frame),
            ProcessResult::Ignored,
            "size {size} must be rejected"
        );
    }
    assert_eq!(assembler.rejected_frames(), 3);
    assert_eq!(assembler.lost_fragments(), 0);
}

//==================================================================================Session restart

/// 20-byte message `first_byte, first_byte + 1, ...` as the three frames of `sequence_id`.
fn frames_of_20_bytes(sequence_id: u8, first_byte: u8) -> [[u8; 8]; 3] {
    let b = |i: u8| first_byte + i;
    let header = sequence_id << 5;
    [
        [header, 20, b(0), b(1), b(2), b(3), b(4), b(5)],
        [header | 1, b(6), b(7), b(8), b(9), b(10), b(11), b(12)],
        [header | 2, b(13), b(14), b(15), b(16), b(17), b(18), b(19)],
    ]
}

fn completed_20_bytes(first_byte: u8, destination: Option<u8>) -> ProcessResult {
    let mut payload = [0; MAX_FAST_PACKET_PAYLOAD];
    for (i, byte) in payload[..20].iter_mut().enumerate() {
        *byte = first_byte + i as u8;
    }
    ProcessResult::MessageComplete(CompletedMessage {
        payload,
        len: 20,
        destination,
    })
}

#[test]
/// A sender that restarts a message (same source, PGN and sequence) replaces its
/// stale session instead of opening a second slot the continuations would miss.
fn restarted_first_frame_replaces_stale_session() {
    let mut assembler = FastPacketAssembler::new();
    let frames = frames_of_20_bytes(3, 1);

    assert_eq!(
        assembler.process_frame(0, can_id(129029, 10), &frames[0]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(10, can_id(129029, 10), &frames[1]),
        ProcessResult::FragmentConsumed
    );
    // The sender starts over.
    assert_eq!(
        assembler.process_frame(20, can_id(129029, 10), &frames[0]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(30, can_id(129029, 10), &frames[1]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(40, can_id(129029, 10), &frames[2]),
        completed_20_bytes(1, None)
    );
    assert_eq!(assembler.lost_fragments(), 0);
    assert_eq!(assembler.expired_sessions(), 0);
}

#[test]
/// Two messages of one PGN from one source, told apart by sequence ID (130822
/// carries both a 223-byte Bulk Report and a 7-byte Object Ping), both complete.
fn interleaved_messages_of_one_pgn_from_one_source_both_complete() {
    let mut assembler = FastPacketAssembler::with_pgns(&[130822]);
    let a = frames_of_20_bytes(1, 1);
    let b = frames_of_20_bytes(2, 101);

    for frame in [&a[0], &b[0], &a[1], &b[1]] {
        assert_eq!(
            assembler.process_frame(0, can_id(130822, 10), frame),
            ProcessResult::FragmentConsumed
        );
    }
    assert_eq!(
        assembler.process_frame(0, can_id(130822, 10), &a[2]),
        completed_20_bytes(1, None)
    );
    assert_eq!(
        assembler.process_frame(0, can_id(130822, 10), &b[2]),
        completed_20_bytes(101, None)
    );
}

//==================================================================================Pool size

#[test]
/// The pool size is a const parameter: eight sources in flight fit a pool of
/// eight, and the ninth is refused, as the default pool refuses its fifth.
fn pool_size_is_configurable() {
    let mut assembler = FastPacketAssembler::<8>::with_pool(FAST_PACKET_PGNS);
    let frame0: [u8; 8] = [0b000_00000, 10, 1, 2, 3, 4, 5, 6];

    for source in 0..8 {
        assert_eq!(
            assembler.process_frame(0, can_id(129540, source), &frame0),
            ProcessResult::FragmentConsumed
        );
    }
    assert_eq!(assembler.pool_exhausted(), 0);

    assert_eq!(
        assembler.process_frame(0, can_id(129540, 8), &frame0),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.pool_exhausted(), 1);
}

//==================================================================================Frame length (DLC)

const TEN_BYTES: [u8; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

fn completed(payload: &[u8]) -> ProcessResult {
    let mut buffer = [0; MAX_FAST_PACKET_PAYLOAD];
    buffer[..payload.len()].copy_from_slice(payload);
    ProcessResult::MessageComplete(CompletedMessage {
        payload: buffer,
        len: payload.len(),
        destination: None,
    })
}

#[test]
/// AUD-010: a first frame of DLC 2 announcing ten bytes, then a continuation made of
/// its header alone, delivers nothing, whatever the padding a caller would have added.
fn truncated_frames_never_complete_a_message() {
    for fill in [0x00, 0xFF] {
        let mut assembler = FastPacketAssembler::with_pgns(&[129540]);
        let mut first = [fill; 8];
        first[..2].copy_from_slice(&[0, 10]);
        let mut last = [fill; 8];
        last[0] = 1;

        assert_eq!(
            assembler.process_frame(0, can_id(129540, 42), &first[..2]),
            ProcessResult::Ignored
        );
        assert_eq!(
            assembler.process_frame(1, can_id(129540, 42), &last[..1]),
            ProcessResult::Ignored
        );
        assert_eq!(assembler.rejected_frames(), 1);
        assert_eq!(assembler.lost_fragments(), 1);
    }
}

#[test]
/// A complete first frame followed by a truncated last frame: the session is dropped.
fn truncated_continuation_drops_the_session() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);
    let first = [0, 10, 1, 2, 3, 4, 5, 6];

    assert_eq!(
        assembler.process_frame(0, id, &first),
        ProcessResult::FragmentConsumed
    );
    // Four bytes are still owed: the last frame needs five bytes, it has four.
    assert_eq!(
        assembler.process_frame(1, id, &[1, 7, 8, 9, 10][..4]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);
    // The complete frame that follows finds no session.
    assert_eq!(
        assembler.process_frame(2, id, &[1, 7, 8, 9, 10]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 2);
}

#[test]
/// A last frame shorter than 8, holding exactly what is left, completes the message.
fn short_last_frame_with_exactly_its_bytes_completes() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);

    assert_eq!(
        assembler.process_frame(0, id, &[0, 10, 1, 2, 3, 4, 5, 6]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(1, id, &[1, 7, 8, 9, 10]),
        completed(&TEN_BYTES)
    );
    assert_eq!(assembler.rejected_frames() + assembler.lost_fragments(), 0);
}

#[test]
/// A first frame of a message of 6 bytes or less needs exactly `2 + size` bytes.
fn short_message_needs_its_header_and_its_bytes() {
    let mut assembler = FastPacketAssembler::with_pgns(FAST_PACKET_PGNS_ALL);
    let id = can_id(130824, 9);
    let frame = [0, 3, 0xA1, 0xA2, 0xA3, 0xFF, 0xFF, 0xFF];

    assert_eq!(
        assembler.process_frame(0, id, &frame[..5]),
        completed(&[0xA1, 0xA2, 0xA3])
    );
    // Padded to 8, also fine.
    assert_eq!(
        assembler.process_frame(1, id, &frame),
        completed(&[0xA1, 0xA2, 0xA3])
    );
    assert_eq!(
        assembler.process_frame(2, id, &frame[..4]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.rejected_frames(), 1);

    let six = [0, 6, 1, 2, 3, 4, 5, 6];
    assert_eq!(
        assembler.process_frame(3, id, &six[..7]),
        ProcessResult::Ignored
    );
    assert_eq!(
        assembler.process_frame(4, id, &six),
        completed(&[1, 2, 3, 4, 5, 6])
    );
    assert_eq!(assembler.rejected_frames(), 2);
}

#[test]
/// A first frame announcing more than six bytes needs all of its eight.
fn long_message_first_frame_needs_eight_bytes() {
    let mut assembler = FastPacketAssembler::new();
    let first = [0, 10, 1, 2, 3, 4, 5, 6];

    assert_eq!(
        assembler.process_frame(0, can_id(129540, 42), &first[..7]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.rejected_frames(), 1);
    assert_eq!(assembler.pool_exhausted(), 0);
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);
}

#[test]
/// A middle continuation carries seven bytes: a DLC of 7 is one short.
fn middle_continuation_needs_eight_bytes() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);

    assembler.process_frame(0, id, &[0, 20, 1, 2, 3, 4, 5, 6]);
    assert_eq!(
        assembler.process_frame(1, id, &[1, 7, 8, 9, 10, 11, 12][..7]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);
}

#[test]
/// No classic CAN frame holds 0 or more than 8 bytes: refused, first frame or not.
fn frames_of_no_bytes_or_more_than_eight_are_rejected() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);

    assert_eq!(assembler.process_frame(0, id, &[]), ProcessResult::Ignored);
    assert_eq!(
        assembler.process_frame(0, id, &[0, 10, 1, 2, 3, 4, 5, 6, 7]),
        ProcessResult::Ignored
    );
    assembler.process_frame(0, id, &[0, 10, 1, 2, 3, 4, 5, 6]);
    assert_eq!(
        assembler.process_frame(1, id, &[1, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF, 0xFF]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.rejected_frames(), 3);
    // The session survives the refused frame, and completes.
    assert_eq!(
        assembler.process_frame(2, id, &[1, 7, 8, 9, 10, 0xFF, 0xFF, 0xFF]),
        completed(&TEN_BYTES)
    );
}

//==================================================================================Destination in the key

#[test]
/// Two addressed messages of one PGN, from one source with one sequence ID, to two
/// destinations at once, interleaved frame by frame: each is delivered intact.
fn addressed_messages_to_two_destinations_do_not_share_a_session() {
    let mut assembler = FastPacketAssembler::with_pgns(&[126208]);
    let to_10 = can_id_to(126208, 90, 10);
    let to_11 = can_id_to(126208, 90, 11);
    let for_10 = frames_of_20_bytes(3, 1);
    let for_11 = frames_of_20_bytes(3, 101);

    for index in 0..2 {
        assert_eq!(
            assembler.process_frame(0, to_10, &for_10[index]),
            ProcessResult::FragmentConsumed
        );
        assert_eq!(
            assembler.process_frame(0, to_11, &for_11[index]),
            ProcessResult::FragmentConsumed
        );
    }
    assert_eq!(
        assembler.process_frame(0, to_10, &for_10[2]),
        completed_20_bytes(1, Some(10))
    );
    assert_eq!(
        assembler.process_frame(0, to_11, &for_11[2]),
        completed_20_bytes(101, Some(11))
    );
    assert_eq!(assembler.lost_fragments(), 0);
}

#[test]
/// A PDU2 message has no destination; a PDU1 one sent to the global address keeps it.
fn destination_is_none_for_pdu2_and_the_address_for_pdu1() {
    let frames = frames_of_20_bytes(0, 1);
    let mut assembler = FastPacketAssembler::with_pgns(&[126208, 129029]);

    for (id, destination) in [
        (can_id(129029, 10), None),
        (can_id_to(126208, 10, 255), Some(255)),
        (can_id_to(126208, 10, 0), Some(0)),
    ] {
        assembler.process_frame(0, id, &frames[0]);
        assembler.process_frame(0, id, &frames[1]);
        assert_eq!(
            assembler.process_frame(0, id, &frames[2]),
            completed_20_bytes(1, destination)
        );
    }
}

//==================================================================================Reordered fragments

/// The frames of the message `0, 1, 2, …` of `len` bytes (more than 6): index 0 first,
/// then the continuations, the last one holding exactly its bytes.
struct Frames {
    data: [[u8; 8]; 32],
    dlc: [usize; 32],
    count: usize,
}

impl Frames {
    fn of_message(len: u8) -> Self {
        let mut frames = Frames {
            data: [[0xFF; 8]; 32],
            dlc: [0; 32],
            count: 1,
        };
        frames.data[0][1] = len;
        for byte in 0..len {
            let (frame, offset) = match byte {
                0..=5 => (0, 2 + byte as usize),
                _ => ((byte as usize - 6) / 7 + 1, (byte as usize - 6) % 7 + 1),
            };
            frames.data[frame][0] = frame as u8;
            frames.data[frame][offset] = byte;
            frames.dlc[frame] = offset + 1;
            frames.count = frame + 1;
        }
        frames
    }

    fn get(&self, index: usize) -> &[u8] {
        &self.data[index][..self.dlc[index]]
    }
}

fn message_bytes(len: u8) -> ProcessResult {
    let mut payload = [0; MAX_FAST_PACKET_PAYLOAD];
    for (i, byte) in payload[..len as usize].iter_mut().enumerate() {
        *byte = i as u8;
    }
    completed(&payload[..len as usize])
}

#[test]
/// Continuations 3, 1, 2 after the first frame give the intact message.
fn continuations_in_any_order_complete_the_message() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);
    let frames = Frames::of_message(27);
    assert_eq!(frames.count, 4);

    assert_eq!(
        assembler.process_frame(0, id, frames.get(0)),
        ProcessResult::FragmentConsumed
    );
    for index in [3, 1] {
        assert_eq!(
            assembler.process_frame(1, id, frames.get(index)),
            ProcessResult::FragmentConsumed
        );
    }
    assert_eq!(
        assembler.process_frame(2, id, frames.get(2)),
        message_bytes(27)
    );
    assert_eq!(assembler.lost_fragments(), 0);
}

#[test]
/// A short last frame arriving before the others still lands at its own offset.
fn short_last_frame_first_lands_at_its_offset() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);
    let frames = Frames::of_message(26); // last frame: index and 6 bytes

    assembler.process_frame(0, id, frames.get(0));
    for index in [3, 2] {
        assert_eq!(
            assembler.process_frame(0, id, frames.get(index)),
            ProcessResult::FragmentConsumed
        );
    }
    assert_eq!(
        assembler.process_frame(0, id, frames.get(1)),
        message_bytes(26)
    );
}

#[test]
/// Every length a Fast Packet carries, continuations in reverse order, last frame exact.
fn every_length_reassembles_from_reversed_continuations() {
    for len in 7..=223u8 {
        let mut assembler = FastPacketAssembler::new();
        let id = can_id(129540, 42);
        let frames = Frames::of_message(len);

        assembler.process_frame(0, id, frames.get(0));
        for index in (2..frames.count).rev() {
            assert_eq!(
                assembler.process_frame(0, id, frames.get(index)),
                ProcessResult::FragmentConsumed,
                "length {len}"
            );
        }
        assert_eq!(
            assembler.process_frame(0, id, frames.get(1)),
            message_bytes(len),
            "length {len}"
        );
        assert_eq!(assembler.lost_fragments(), 0);
    }
}

#[test]
/// A frame that arrives twice resets the session: nothing is delivered, the rest is orphaned.
fn duplicate_continuation_resets_the_session() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);
    let frames = Frames::of_message(20);

    assembler.process_frame(0, id, frames.get(0));
    assembler.process_frame(0, id, frames.get(1));
    assert_eq!(
        assembler.process_frame(0, id, frames.get(1)),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);
    assert_eq!(
        assembler.process_frame(0, id, frames.get(2)),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 2);
}

#[test]
/// An index past the frames the first frame announced resets the session.
fn continuation_index_past_the_announced_frames_resets_the_session() {
    let mut assembler = FastPacketAssembler::new();
    let id = can_id(129540, 42);
    let frames = Frames::of_message(20); // frames 0, 1, 2

    assembler.process_frame(0, id, frames.get(0));
    assert_eq!(
        assembler.process_frame(0, id, &[3, 1, 2, 3, 4, 5, 6, 7]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);
}

#[test]
/// A continuation that never comes leaves the session to expire, and the slot is
/// counted as expired when a new message takes it.
fn missing_continuation_expires_after_the_timeout() {
    let mut assembler = FastPacketAssembler::<1>::with_pool(&[129540]);
    let id = can_id(129540, 42);
    let frames = Frames::of_message(20);

    assembler.process_frame(0, id, frames.get(0));
    assembler.process_frame(10, id, frames.get(2));
    // Frame 1 comes more than the timeout after the last fragment: too late.
    assert_eq!(
        assembler.process_frame(10 + SESSION_TIMEOUT_MS + 1, id, frames.get(1)),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.expired_sessions(), 0);
    assert_eq!(
        assembler.process_frame(10 + SESSION_TIMEOUT_MS + 2, id, frames.get(0)),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(assembler.expired_sessions(), 1);
}

//==================================================================================Truncated first frame replaces long

#[test]
fn truncated_first_frame_invalidates_only_the_session_of_its_key() {
    let id = can_id_to(126208, 42, 10);
    let other = can_id_to(126208, 42, 11);
    let old = frames_of_20_bytes(3, 1);
    let next = frames_of_20_bytes(3, 31);
    let unrelated = frames_of_20_bytes(3, 61);

    for truncated in [&next[0][..1], &next[0][..2], &next[0][..7], &[0x60, 3, 31]] {
        let mut assembler = FastPacketAssembler::<2>::with_pool(&[126208]);
        assert_eq!(
            assembler.process_frame(0, id, &old[0]),
            ProcessResult::FragmentConsumed
        );
        assert_eq!(
            assembler.process_frame(0, other, &unrelated[0]),
            ProcessResult::FragmentConsumed
        );
        assert_eq!(
            assembler.process_frame(1, id, truncated),
            ProcessResult::Ignored
        );
        assert_eq!(assembler.rejected_frames(), 1);

        let first = assembler.process_frame(2, id, &next[1]);
        let last = assembler.process_frame(3, id, &next[2]);
        assert!(
            !matches!(last, ProcessResult::MessageComplete(_)),
            "a truncated restart must not mix two messages"
        );
        assert_eq!(first, ProcessResult::Ignored);
        assert_eq!(last, ProcessResult::Ignored);
        assert_eq!(assembler.lost_fragments(), 2);

        let new_id = can_id_to(126208, 42, 12);
        assert_eq!(
            assembler.process_frame(3, new_id, &next[0]),
            ProcessResult::FragmentConsumed
        );
        assert_eq!(assembler.pool_exhausted(), 0);
        assert_eq!(
            assembler.process_frame(4, other, &unrelated[1]),
            ProcessResult::FragmentConsumed
        );
        assert_eq!(
            assembler.process_frame(5, other, &unrelated[2]),
            completed_20_bytes(61, Some(11))
        );
    }
}

#[test]
fn impossible_first_frame_size_invalidates_only_the_session_of_its_key() {
    let id = can_id_to(126208, 42, 10);
    let other = can_id_to(126208, 42, 11);
    let unmatched = can_id_to(126208, 42, 12);
    let old = [0x60, 10, 1, 2, 3, 4, 5, 6];
    let last = [0x61, 7, 8, 9, 10];

    for size in [0, MAX_FAST_PACKET_PAYLOAD as u8 + 1] {
        for now in [1, SESSION_TIMEOUT_MS + 1] {
            let mut assembler = FastPacketAssembler::<2>::with_pool(&[126208]);
            assert_eq!(
                assembler.process_frame(0, id, &old),
                ProcessResult::FragmentConsumed
            );
            assert_eq!(
                assembler.process_frame(now - 1, other, &old),
                ProcessResult::FragmentConsumed
            );

            let invalid = [0x60, size, 31, 32, 33, 34, 35, 36];
            assert_eq!(
                assembler.process_frame(now, unmatched, &invalid),
                ProcessResult::Ignored
            );
            assert_eq!(assembler.expired_sessions(), 0);
            assert_eq!(
                assembler.process_frame(now, id, &invalid),
                ProcessResult::Ignored
            );
            assert_eq!(assembler.rejected_frames(), 2);
            assert_eq!(
                assembler.expired_sessions(),
                u32::from(now > SESSION_TIMEOUT_MS)
            );
            assert_eq!(assembler.lost_fragments(), 0);
            assert_eq!(
                assembler.process_frame(now, id, &last),
                ProcessResult::Ignored
            );
            assert_eq!(assembler.lost_fragments(), 1);

            assert_eq!(
                assembler.process_frame(now, unmatched, &old),
                ProcessResult::FragmentConsumed
            );
            assert_eq!(assembler.pool_exhausted(), 0);
            let ProcessResult::MessageComplete(message) =
                assembler.process_frame(now, other, &last)
            else {
                panic!("the other destination must still complete");
            };
            assert_eq!(&message.payload[..message.len], &TEN_BYTES);
            assert_eq!(message.destination, Some(11));
        }
    }
}

//==================================================================================Short replaces long

#[test]
/// AUD-011: a short message with the key of an open long one replaces it. The old
/// continuation is ignored and the slot is free at once, though the short message
/// itself never took a slot.
fn short_first_frame_invalidates_the_session_of_its_key() {
    let mut assembler = FastPacketAssembler::<1>::with_pool(&[129540]);
    let id = can_id(129540, 42);

    assert_eq!(
        assembler.process_frame(0, id, &[0x60, 10, 1, 2, 3, 4, 5, 6]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(
        assembler.process_frame(1, id, &[0x60, 3, 0xA1, 0xA2, 0xA3]),
        completed(&[0xA1, 0xA2, 0xA3])
    );
    assert_eq!(assembler.sessions[0].state, SessionState::Inactive);

    // The old message's continuation has nothing to join.
    assert_eq!(
        assembler.process_frame(2, id, &[0x61, 7, 8, 9, 10]),
        ProcessResult::Ignored
    );
    assert_eq!(assembler.lost_fragments(), 1);

    // The only slot is free for a message of another key right away.
    assert_eq!(
        assembler.process_frame(2, can_id(129540, 43), &[0x80, 10, 1, 2, 3, 4, 5, 6]),
        ProcessResult::FragmentConsumed
    );
    assert_eq!(assembler.pool_exhausted(), 0);
}

#[test]
/// A short message is delivered with every slot busy, and leaves the others alone.
fn short_first_frame_is_accepted_with_a_full_pool_and_keeps_other_sessions() {
    let mut assembler = FastPacketAssembler::<1>::with_pool(&[129540]);

    assembler.process_frame(0, can_id(129540, 42), &[0x60, 10, 1, 2, 3, 4, 5, 6]);
    // Another key: the pool is full, the short message does not need a slot.
    assert_eq!(
        assembler.process_frame(1, can_id(129540, 43), &[0x60, 3, 0xA1, 0xA2, 0xA3]),
        completed(&[0xA1, 0xA2, 0xA3])
    );
    assert_eq!(assembler.pool_exhausted(), 0);
    assert_eq!(
        assembler.process_frame(2, can_id(129540, 42), &[0x61, 7, 8, 9, 10]),
        completed(&TEN_BYTES)
    );
}
