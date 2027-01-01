//! Each repeating group has a type named after its PGN struct, so two PGNs whose groups
//! start with the same field can be compiled together.
#![cfg(feature = "full-pgns")]
use korri_n2k::infra::codec::traits::PgnData;
use korri_n2k::protocol::messages::*;

/// 127503 and 127504 both repeat a `line`. Bytes written by hand from CANboat.
#[test]
fn ac_input_and_output_lines_are_two_types() {
    let line = Pgn127504LineInfo {
        voltage: 230.0,
        current: 1.5,
        frequency: 50.0,
        ..Default::default()
    };
    let mut output = Pgn127504::new();
    output.instance = 3;
    output.number_of_lines = 1;
    output.lines_count = 1;
    output.lines[0] = line;

    let mut buffer = [0u8; 223];
    let len = output.to_payload(&mut buffer).unwrap();
    // Instance, one line, then 23000 (0.01 V), 15 (0.1 A) and 5000 (0.01 Hz) after the
    // line, waveform and reserved bits.
    assert_eq!(buffer[..2], [3, 1]);
    assert_eq!(buffer[3..9], [0xD8, 0x59, 0x0F, 0x00, 0x88, 0x13]);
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
