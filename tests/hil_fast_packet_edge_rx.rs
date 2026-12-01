#[path = "../hil/firmware/src/fast_packet_rx.rs"]
mod fast_packet_rx;

use fast_packet_rx::{injected_payload, RxCheck, PAYLOAD_LEN};
use korri_n2k::protocol::transport::{can_frame::CanFrame, can_id::CanId};

fn frame(sequence: u8, index: u8, len: usize) -> CanFrame {
    let payload = injected_payload(sequence);
    let mut data = [0xFF; 8];
    data[0] = (sequence << 5) | index;
    if index == 0 {
        data[1] = PAYLOAD_LEN as u8;
        data[2..].copy_from_slice(&payload[..6]);
    } else {
        let offset = 6 + 7 * (usize::from(index) - 1);
        let size = (PAYLOAD_LEN - offset).min(7);
        data[1..1 + size].copy_from_slice(&payload[offset..offset + size]);
    }
    CanFrame {
        id: CanId(0x09F2_015B),
        data,
        len,
    }
}

fn edge_frames() -> impl Iterator<Item = (u64, CanFrame)> {
    [
        [(0, 8), (1, 8), (2, 8), (3, 7)],
        [(0, 2), (1, 8), (2, 8), (3, 8)],
        [(0, 8), (1, 8), (2, 8), (3, 6)],
        [(0, 8), (1, 8), (2, 8), (3, 8)],
        [(0, 8), (3, 8), (2, 8), (1, 8)],
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(sequence, frames)| frames.map(|(index, len)| frame(sequence as u8, index, len)))
    .enumerate()
    .map(|(i, frame)| (i as u64 * 2, frame))
}

fn check_edge(frames: impl IntoIterator<Item = (u64, CanFrame)>) -> Result<bool, &'static str> {
    let mut check = RxCheck::edge();
    for (now_ms, frame) in frames {
        if check.check(now_ms, &frame)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[test]
fn rx_fast_packet_edge_requires_the_truncated_first_frame() {
    let without_first = edge_frames().filter(|(_, frame)| frame.data[0] != 0x20);
    assert_eq!(
        check_edge(without_first),
        Err("missing or unexpected edge frame")
    );
    let wrong_size = edge_frames().map(|(now, mut frame)| {
        if frame.data[0] == 0x20 {
            frame.data[1] = 0;
        }
        (now, frame)
    });
    assert_eq!(
        check_edge(wrong_size),
        Err("missing or unexpected edge frame")
    );
}

#[test]
fn rx_fast_packet_edge_requires_the_truncated_last_frame() {
    let without_last = edge_frames().filter(|(_, frame)| frame.data[0] != 0x43);
    assert_eq!(
        check_edge(without_last),
        Err("missing or unexpected edge frame")
    );
}

#[test]
fn rx_fast_packet_edge_requires_the_short_last_frames_session_to_be_live() {
    // Delay the truncated last frame and everything after it, preserving order.
    let delayed_last = edge_frames()
        .enumerate()
        .map(|(i, (now, frame))| (if i >= 11 { now + 600 } else { now }, frame));
    assert_eq!(check_edge(delayed_last), Err("expired Fast Packet session"));
}

#[test]
fn rx_fast_packet_edge_passes_only_after_the_complete_transcript() {
    assert_eq!(check_edge(edge_frames().take(19)), Ok(false));
    assert_eq!(check_edge(edge_frames()), Ok(true));
    let corrupted = edge_frames().map(|(now, mut frame)| {
        if frame.data[0] == 0x81 {
            frame.data[1] ^= 1;
        }
        (now, frame)
    });
    assert_eq!(check_edge(corrupted), Err("corrupt or unexpected message"));
}

#[test]
fn rx_fast_packet_nominal_still_delivers_the_expected_payload() {
    let mut check = RxCheck::new(&[2]);
    for i in 0..4 {
        assert_eq!(check.check(u64::from(i), &frame(2, i, 8)), Ok(i == 3));
    }
}
