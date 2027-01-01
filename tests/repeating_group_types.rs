//! Each repeating group has a type named after its PGN struct, so two PGNs whose groups
//! start with the same field can be compiled together.
#![cfg(feature = "full-pgns")]
use korri_n2k::infra::codec::traits::PgnData;
use korri_n2k::protocol::lookups::{Line, Waveform};
use korri_n2k::protocol::messages::*;

/// 127503 and 127504 both repeat a `line`. Bytes written by hand from CANboat.
#[test]
fn ac_input_and_output_lines_are_two_types() {
    let line = Pgn127504LineInfo {
        line: Line::Line2,
        waveform: Waveform::ModifiedSineWave,
        reserved: 0, // sent as ones, whatever it holds
        voltage: 230.0,
        current: 1.5,
        frequency: 50.0,
        breaker_size: 16.0,
        real_power: 345,
        reactive_power: 250,
        power_factor: 0.95,
    };
    let mut output = Pgn127504::new();
    output.instance = 3;
    output.number_of_lines = 1;
    output.lines_count = 1;
    output.lines[0] = line;

    let mut buffer = [0u8; 223];
    let len = output.to_payload(&mut buffer).unwrap();
    #[rustfmt::skip]
    let expected = [
        3, 1, // instance, one line
        0xE5, // from the low bits: line 01, waveform 001, reserved 111
        0xD8, 0x59, // 23000 x 0.01 V
        0x0F, 0x00, // 15 x 0.1 A
        0x88, 0x13, // 5000 x 0.01 Hz
        0xA0, 0x00, // 160 x 0.1 A
        0x59, 0x01, 0x00, 0x00, // 345 W
        0xFA, 0x00, 0x00, 0x00, // 250 VAR
        0x5F, // 95 x 0.01
    ];
    assert_eq!(buffer[..len], expected);
    assert_eq!(Pgn127504::from_payload(&buffer[..len]).unwrap(), output);

    let _: [Pgn127503LineInfo; 2] = [Pgn127503LineInfo::default(); 2];
}

/// A variant's group carries the variant's name: another variant of 126720 may one day
/// repeat the same first field.
#[test]
fn a_variant_group_is_named_after_the_variant() {
    let pgn = Pgn126720AirmarCalibrateSpeed::new();
    let group: [Pgn126720AirmarCalibrateSpeedInputFrequencyInfo; 1] = [pgn.input_frequencys[0]];
    assert_eq!(group[0], Default::default());
}

/// Decodes bytes written by hand, and expects the same bytes back.
fn round_trip<T: PgnData>(bytes: &[u8]) -> T {
    let pgn = T::from_payload(bytes).expect("decodes");
    let mut buffer = [0u8; 223];
    let len = pgn.to_payload(&mut buffer).expect("encodes");
    assert_eq!(&buffer[..len], bytes);
    pgn
}

/// The names have different lengths, so the second waypoint is not where a fixed stride
/// would put it. The layout of a waypoint is the one of 130067 and, cut short, 130068.
#[test]
fn waypoints_with_names_of_different_lengths() {
    #[rustfmt::skip]
    let bytes = [
        1, 0, 2, 0, 2, 0, 7, 0, 0xFF, 0xFF, // start, two items, two valid, database, reserved
        0x10, 0, 3, 1, b'A', // id 16, "A": length, ASCII, text
        0x40, 0x13, 0xB0, 0xE3, // -47.5 degrees
        0x20, 0xE9, 0xEF, 0x01, // 3.25 degrees
        0x11, 0, 6, 1, b'P', b'O', b'R', b'T', // id 17, "PORT"
        0x00, 0xE1, 0xF5, 0x05, // 10 degrees
        0x00, 0x74, 0x79, 0xB8, // -120 degrees
    ];
    let pgn: Pgn130074 = round_trip(&bytes);
    assert_eq!(pgn.wp_ids_count, 2);
    let [first, second] = [pgn.wp_ids[0], pgn.wp_ids[1]];
    assert_eq!((first.wp_id, second.wp_id), (16, 17));
    assert_eq!(first.wp_name.as_slice(), b"\x01A");
    assert_eq!(second.wp_name.as_slice(), b"\x01PORT");
    assert_eq!((first.wp_latitude, first.wp_longitude), (-47.5, 3.25));
    assert_eq!((second.wp_latitude, second.wp_longitude), (10.0, -120.0));
}

#[test]
fn a_cross_track_limit_is_signed() {
    #[rustfmt::skip]
    let bytes = [
        1, 0, 2, 0, 2, 0, // start, two items, two with a limit
        7, 0, 9, 0, 3, 0, 0x9C, 0xFF, 0xFD, // database, route, rps, -100, method 1
        7, 0, 9, 0, 4, 0, 0x64, 0x00, 0xFC, // same route, rps 4, 100, method 0
    ];
    let pgn: Pgn130069 = round_trip(&bytes);
    let limits = pgn
        .database_ids
        .map(|leg| leg.xte_limit_in_the_leg_after_wp);
    assert_eq!(limits[..2], [-100, 100]);
}

#[test]
fn ais_acknowledgements_keep_their_station() {
    #[rustfmt::skip]
    let bytes = [
        5, 0x07, // sequence, message 7
        0xC1, 0xBE, 0x87, 0x0D, // from 227000001
        0x03, 2, // reserved bits, two acknowledgements
        0xC2, 0xBE, 0x87, 0x0D, 0xFD, // 227000002, sequence 1
        0xC3, 0xBE, 0x87, 0x0D, 0xFE, // 227000003, sequence 2
    ];
    let pgn: Pgn129816 = round_trip(&bytes);
    let to = pgn.destination_ids;
    assert_eq!(
        (to[0].destination_id, to[0].sequence_number),
        (227_000_002, 1)
    );
    assert_eq!(
        (to[1].destination_id, to[1].sequence_number),
        (227_000_003, 2)
    );
}
