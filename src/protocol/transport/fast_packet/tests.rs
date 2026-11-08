//! Integration tests combining the Fast Packet builder and assembler.
use crate::protocol::transport::fast_packet::{
    assembler::{FastPacketAssembler, ProcessResult},
    builder::FastPacketBuilder,
};

#[test]
/// Validate a round-trip for a modest 15-byte payload.
fn test_roundtrip_15_bytes() {
    let original = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let pgn = 129540;
    let fake_timer_ms = 10;

    // Fragmentation
    let builder = FastPacketBuilder::new(pgn, 42, None, &original);
    let iter = builder.build();

    // Reassembly
    let mut assembler = FastPacketAssembler::new();
    let mut result = None;

    for frame_result in iter {
        let frame = frame_result.unwrap();
        if let ProcessResult::MessageComplete(msg) =
            assembler.process_frame(fake_timer_ms, frame.id, &frame.data[..frame.len])
        {
            result = Some(msg);
            break;
        }
    }

    let msg = result.expect("Message complet");
    assert_eq!(msg.len, 15);
    assert_eq!(&msg.payload[..15], &original);
}

#[test]
/// Maximum payload: 223 bytes fragmented and reassembled.
fn test_roundtrip_max_payload() {
    let original = [0x42; 223];
    let pgn = 129540;
    let fake_timer_ms: u64 = 10;

    // PGN 129540 is PDU2 (broadcast)
    let builder = FastPacketBuilder::new(pgn, 30, None, &original);
    let iter = builder.build();

    let mut assembler = FastPacketAssembler::new();
    let mut result = None;

    for frame_result in iter {
        let frame = frame_result.unwrap();
        if let ProcessResult::MessageComplete(msg) =
            assembler.process_frame(fake_timer_ms, frame.id, &frame.data[..frame.len])
        {
            result = Some(msg);
            break;
        }
    }

    let msg = result.unwrap();
    assert_eq!(msg.len, 223);
    assert_eq!(&msg.payload[..223], &original);
}

#[test]
/// Interleaved sessions of two PGNs and two sources must remain independent: each
/// stream completes exactly once, with its own bytes.
fn test_roundtrip_with_interleaved_frames() {
    let fake_timer_ms: u64 = 10;
    let payload_a = [0xAA; 20];
    let payload_b = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F,
    ];

    let mut iter_a = FastPacketBuilder::new(129540, 10, None, &payload_a).build();
    let mut iter_b = FastPacketBuilder::new(129029, 20, None, &payload_b).build();

    let mut assembler = FastPacketAssembler::new();
    let mut completed_a = None;
    let mut completed_b = None;

    // Interleave: A, B, A, B, A... Each frame goes in under its own identifier.
    loop {
        let frame_a = iter_a.next();
        let frame_b = iter_b.next();
        if frame_a.is_none() && frame_b.is_none() {
            break;
        }
        for (frame, slot) in [(frame_a, &mut completed_a), (frame_b, &mut completed_b)] {
            let Some(frame) = frame else { continue };
            let frame = frame.unwrap();
            if let ProcessResult::MessageComplete(msg) =
                assembler.process_frame(fake_timer_ms, frame.id, &frame.data[..frame.len])
            {
                assert!(slot.replace(msg).is_none(), "a stream completed twice");
            }
        }
    }

    let msg_a = completed_a.expect("stream A must complete");
    assert_eq!(&msg_a.payload[..msg_a.len], &payload_a);
    let msg_b = completed_b.expect("stream B must complete");
    assert_eq!(&msg_b.payload[..msg_b.len], &payload_b);
}
