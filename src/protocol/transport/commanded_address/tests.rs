use super::*;
use crate::protocol::transport::can_id::CanId;

fn frame(pgn: u32, data: [u8; 8]) -> CanFrame {
    CanFrame {
        id: CanId::builder(pgn, 17)
            .to_destination(address::GLOBAL)
            .build()
            .unwrap(),
        data,
        len: 8,
    }
}

fn frames() -> [CanFrame; 3] {
    [
        frame(TP_CM, [0x20, 9, 0, 2, 0xFF, 0xD8, 0xFE, 0]),
        frame(TP_DT, [1, 0xEF, 0xCD, 0xAB, 0x90, 0x78, 0x56, 0x34]),
        frame(TP_DT, [2, 0x12, 251, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
    ]
}

#[test]
fn commanded_address_bam_delivers_only_once_after_both_packets() {
    let mut rx = CommandedAddressRx::default();
    let [bam, first, last] = frames();
    assert_eq!(rx.process_frame(0, &first), None);
    assert_eq!(rx.process_frame(50, &bam), None);
    assert_eq!(rx.process_frame(100, &first), None);
    assert_eq!(
        rx.process_frame(150, &last),
        Some([0xEF, 0xCD, 0xAB, 0x90, 0x78, 0x56, 0x34, 0x12, 251])
    );
    assert_eq!(rx.process_frame(151, &last), None);
}

#[test]
fn invalid_bam_announcements_do_not_open_a_session() {
    let [bam, first, last] = frames();
    // Wrong control, low/high length, count, reserved byte, or any PGN byte.
    for (offset, value) in [
        (0, 16),
        (1, 8),
        (2, 1),
        (3, 3),
        (4, 0),
        (5, 0),
        (6, 0),
        (7, 1),
    ] {
        let mut rx = CommandedAddressRx::default();
        let mut malformed = bam;
        malformed.data[offset] = value;
        assert_eq!(rx.process_frame(0, &malformed), None);
        assert_eq!(rx.process_frame(50, &first), None);
        assert_eq!(rx.process_frame(100, &last), None);
    }
    for invalid in [
        CanFrame {
            id: CanId::builder(TP_CM, 17)
                .to_destination(42)
                .build()
                .unwrap(),
            ..bam
        },
        CanFrame {
            id: CanId::builder(COMMAND_ADDR_65240, 17).build().unwrap(),
            ..bam
        },
        CanFrame { len: 7, ..bam },
        CanFrame { len: 9, ..bam },
    ] {
        let mut rx = CommandedAddressRx::default();
        assert_eq!(rx.process_frame(0, &invalid), None);
        assert_eq!(rx.process_frame(50, &first), None);
        assert_eq!(rx.process_frame(100, &last), None);
    }
    for source in 252u8..=255 {
        let mut rx = CommandedAddressRx::default();
        let mut transfer = frames();
        for (index, packet) in transfer.iter_mut().enumerate() {
            packet.id.0 = (packet.id.0 & !0xFF) | u32::from(source);
            assert_eq!(rx.process_frame(index as u64 * 50, packet), None);
        }
    }
}

#[test]
fn invalid_packet_sequence_or_dlc_discards_the_session() {
    let [bam, first, last] = frames();
    let mut wrong_index = last;
    wrong_index.data[0] = 3;
    for (after_first, bad) in [
        (false, last),
        (true, first),
        (true, wrong_index),
        (false, CanFrame { len: 7, ..first }),
        (true, CanFrame { len: 3, ..last }),
        (true, CanFrame { len: 9, ..last }),
    ] {
        let mut rx = CommandedAddressRx::default();
        assert_eq!(rx.process_frame(0, &bam), None);
        if after_first {
            assert_eq!(rx.process_frame(50, &first), None);
        }
        assert_eq!(rx.process_frame(100, &bad), None);
        assert_eq!(rx.process_frame(150, &first), None);
        assert_eq!(rx.process_frame(200, &last), None);
    }
}

#[test]
fn fragments_must_match_source_and_global_destination() {
    let [bam, first, last] = frames();
    let mut rx = CommandedAddressRx::default();
    let foreign = |source, destination, frame: CanFrame| CanFrame {
        id: CanId::builder(TP_DT, source)
            .to_destination(destination)
            .build()
            .unwrap(),
        ..frame
    };
    rx.process_frame(0, &bam);
    assert_eq!(
        rx.process_frame(50, &foreign(18, address::GLOBAL, first)),
        None
    );
    assert_eq!(rx.process_frame(100, &foreign(17, 42, first)), None);
    assert_eq!(rx.process_frame(150, &last), None); // Neither foreign packet counted.
    rx.process_frame(200, &bam);
    rx.process_frame(250, &first);
    assert_eq!(
        rx.process_frame(300, &foreign(18, address::GLOBAL, last)),
        None
    );
    assert_eq!(rx.process_frame(350, &foreign(17, 42, last)), None);
    assert!(rx.process_frame(400, &last).is_some());
}

#[test]
fn timeout_applies_to_each_packet_with_inclusive_boundary() {
    let [bam, first, last] = frames();
    let limit = INTER_PACKET_TIMEOUT_MS;
    let start = 1_000_000;
    for (first_delay, last_delay, complete) in [
        (limit, limit, true),
        (limit + 1, 50, false),
        (50, limit + 1, false),
    ] {
        let mut rx = CommandedAddressRx::default();
        rx.process_frame(start, &bam);
        rx.process_frame(start + first_delay, &first);
        assert_eq!(
            rx.process_frame(start + first_delay + last_delay, &last)
                .is_some(),
            complete
        );
    }
}

#[test]
fn replacement_does_not_reuse_fragments() {
    let [bam, first, last] = frames();
    let mut wrong_pgn = bam;
    wrong_pgn.data[5] = 0;
    let mut other_source = bam;
    other_source.id.0 += 1;
    for replacement in [bam, wrong_pgn, CanFrame { len: 0, ..bam }, other_source] {
        let mut rx = CommandedAddressRx::default();
        rx.process_frame(0, &bam);
        rx.process_frame(50, &first);
        assert_eq!(rx.process_frame(100, &replacement), None);
        assert_eq!(rx.process_frame(150, &last), None);
    }
}
