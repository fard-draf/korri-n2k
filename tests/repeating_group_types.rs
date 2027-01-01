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
