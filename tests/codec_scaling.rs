//! Physical value against raw bytes, each direction on its own: a round trip
//! hides a factor or an offset wrong the same way twice. Expected bytes come from
//! the CANboat layout, never from the encoder.
use korri_n2k::error::SerializationError;
use korri_n2k::infra::codec::engine::for_each_field;
use korri_n2k::infra::codec::traits::{FieldAccess, PgnData};
use korri_n2k::{core::PgnValue, protocol::messages::*};

fn encode<T: PgnData>(pgn: &T) -> Result<Vec<u8>, SerializationError> {
    let mut buffer = [0u8; 256];
    let written = pgn.to_payload(&mut buffer)?;
    Ok(buffer[..written].to_vec())
}

fn is_out_of_range(result: Result<Vec<u8>, SerializationError>, field: &str) -> bool {
    matches!(result, Err(SerializationError::ValueOutOfRange { field_id }) if field_id == field)
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

#[test]
fn position_scale_is_exact_in_both_directions() {
    for (raw_lat, raw_lon, lat, lon) in [
        (900_000_000i32, 1_800_000_000i32, 90.0, 180.0),
        (-900_000_000, -1_800_000_000, -90.0, -180.0),
        (477_223_000, -40_022_000, 47.7223, -4.0022),
    ] {
        let mut payload = [0u8; 8];
        payload[..4].copy_from_slice(&raw_lat.to_le_bytes());
        payload[4..].copy_from_slice(&raw_lon.to_le_bytes());

        let decoded = Pgn129025::from_payload(&payload).unwrap();
        assert!((decoded.latitude - lat).abs() < 1e-12, "{lat}");
        assert!((decoded.longitude - lon).abs() < 1e-12, "{lon}");

        let mut position = Pgn129025::new();
        position.latitude = lat;
        position.longitude = lon;
        assert_eq!(encode(&position).unwrap(), payload, "{lat} {lon}");
    }
}

/// At 1e-16 an `f64` near 90 steps by about 142 raw units: the raw is not
/// recovered exactly, only the angle, to far better than a micrometre.
#[test]
fn gnss_position_scale_holds_within_f64_precision() {
    const RAW: i64 = 900_000_000_000_000_000;
    let mut payload = [0u8; 43];
    payload[7..15].copy_from_slice(&RAW.to_le_bytes());
    let decoded = Pgn129029::from_payload(&payload).unwrap();
    assert!((decoded.latitude - 90.0).abs() < 1e-12);

    let mut gnss = Pgn129029::new();
    gnss.latitude = 90.0;
    let bytes = encode(&gnss).unwrap();
    let raw = i64::from_le_bytes(bytes[7..15].try_into().unwrap());
    assert!((raw - RAW).abs() < 1_000, "{raw}");
}

// ---------------------------------------------------------------------------
// Rounding at the edge of a field
// ---------------------------------------------------------------------------

/// Range is checked on the rounded raw: computation noise just below zero is
/// zero, half a step below is not.
#[test]
fn a_value_within_half_a_step_of_the_limit_rounds_onto_it() {
    let mut wind = Pgn130306::new();
    for (speed, raw) in [(-0.001f32, 0u16), (-0.0049, 0), (655.354, 0xFFFF)] {
        wind.wind_speed = speed;
        assert_eq!(encode(&wind).unwrap()[1..3], raw.to_le_bytes(), "{speed}");
    }
    for speed in [-0.0051f32, -0.01, 655.36] {
        wind.wind_speed = speed;
        assert!(is_out_of_range(encode(&wind), "WindSpeed"), "{speed}");
    }
}

// ---------------------------------------------------------------------------
// Repeating groups: 129540, a counter at byte 2 and 12-byte groups, 18 at most.
// ---------------------------------------------------------------------------

fn satellites(count: usize) -> Pgn129540 {
    let mut pgn = Pgn129540::new();
    pgn.prns_count = count;
    pgn
}

#[test]
fn a_counter_past_the_group_capacity_is_refused() {
    assert_eq!(encode(&satellites(18)).unwrap().len(), 3 + 18 * 12);
    // 257 and 511 would be written as 1 and 255 in the 8-bit counter.
    for count in [19, 33, 254, 256, 257, 511] {
        assert!(
            is_out_of_range(encode(&satellites(count)), "SatsInView"),
            "{count}"
        );
    }
}

#[test]
fn a_not_available_counter_is_sent_without_groups() {
    let bytes = encode(&satellites(255)).unwrap();
    assert_eq!(bytes.len(), 3);
    assert_eq!(bytes[2], 0xFF);
}

#[cfg(feature = "full-pgns")]
#[test]
fn a_16_bit_counter_uses_its_own_sentinel() {
    let mut pgn = Pgn130073::new();
    let array_id = Pgn130073::PGN_130073_DESCRIPTOR.repeating_field_sets[0].array_id;
    let counter = {
        let descriptor = &Pgn130073::PGN_130073_DESCRIPTOR;
        descriptor.fields[descriptor.repeating_field_sets[0]
            .count_field_index
            .unwrap()]
        .id
    };
    pgn.set_repetitive_count(array_id, 0).unwrap();
    let empty = encode(&pgn).unwrap();

    pgn.field_mut(counter, PgnValue::U16(255)).unwrap();
    assert!(is_out_of_range(encode(&pgn), counter));
    pgn.field_mut(counter, PgnValue::U16(u16::MAX)).unwrap();
    let bytes = encode(&pgn).unwrap();
    assert_eq!(bytes.len(), empty.len());
    // Nitems, the second 16-bit field.
    assert_eq!(counter, "Nitems");
    assert_eq!(bytes[2..4], [0xFF, 0xFF]);
}

/// 126464 has no counter: nothing on the wire tells the count, so there is no
/// sentinel and the error names the group.
#[cfg(feature = "full-pgns")]
#[test]
fn a_group_without_counter_is_bounded_too() {
    let descriptor = &Pgn126464::PGN_126464_DESCRIPTOR;
    let group = &descriptor.repeating_field_sets[0];
    assert_eq!(group.count_field_index, None);
    assert_eq!(group.max_repetitions, 32);
    let mut pgn = Pgn126464::new();
    pgn.set_repetitive_count(group.array_id, 32).unwrap();
    assert_eq!(encode(&pgn).unwrap().len(), 1 + 32 * 3);
    for count in [33, 255] {
        pgn.pgns_count = count;
        assert!(is_out_of_range(encode(&pgn), group.array_id), "{count}");
    }
}

/// Kept on purpose: refusing the message would lose its valid fields.
#[test]
fn a_received_group_cut_short_yields_the_complete_repetitions() {
    let mut payload = vec![0, 0xFC, 3];
    payload.extend([1u8; 2 * 12 + 5]);
    let decoded = Pgn129540::from_payload(&payload).unwrap();
    assert_eq!(decoded.prns_count, 2);

    // The announced count stays visible to the field visitor.
    let mut announced = None;
    let mut groups = 0;
    for_each_field(
        descriptor(129540).unwrap(),
        &payload,
        |field, reading| match field.id {
            "SatsInView" => announced = reading.raw,
            "Prn" => groups += 1,
            _ => {}
        },
    )
    .unwrap();
    assert_eq!((announced, groups), (Some(3), 2));
}

/// 129285 repetitions carry a text: their size is unknown, so a missing one is not
/// recognised and the message is refused.
#[cfg(feature = "full-pgns")]
#[test]
fn a_received_group_with_text_cut_short_is_refused() {
    let mut route = Pgn129285::new();
    let array_id = Pgn129285::PGN_129285_DESCRIPTOR.repeating_field_sets[0].array_id;
    route.set_repetitive_count(array_id, 2).unwrap();
    for index in 0..2 {
        let mut name = korri_n2k::core::PgnBytes::default();
        name.copy_from_slice(b"\x01WAYPOINT");
        route
            .repetitive_field_mut(array_id, index, "WpName", PgnValue::Bytes(name))
            .unwrap();
    }
    let mut payload = encode(&route).unwrap();
    assert!(Pgn129285::from_payload(&payload).is_ok());
    payload[2] = 3;
    assert!(Pgn129285::from_payload(&payload).is_err());
}

/// A second public counter, ignored by the encoder, once let a caller fill the wrong one
/// and send an empty message.
#[test]
fn a_repeating_group_has_a_single_counter() {
    let mut pgn = Pgn127503::new();
    assert!(!format!("{pgn:?}").contains("number_of_lines"));

    // The CANboat field still reads and writes the one that is left.
    pgn.field_mut("NumberOfLines", PgnValue::U8(1)).unwrap();
    assert_eq!(pgn.lines_count, 1);
    assert_eq!(pgn.field("NumberOfLines"), Some(PgnValue::U8(1)));

    let mut buffer = [0u8; 223];
    let len = pgn.to_payload(&mut buffer).unwrap();
    assert_eq!((len, buffer[1]), (20, 1));
}

// ---------------------------------------------------------------------------
// Offset (J1939 "Excess-K"): the raw is unsigned, whatever CANboat's `Signed`.
// ---------------------------------------------------------------------------

#[cfg(feature = "full-pgns")]
mod offset {
    use super::*;
    use korri_n2k::core::Availability;

    /// 1000 W is `E8 97 35 77` in CANboat's own tests (v9.1.0,
    /// `crates/canboat/tests/format_message.rs`).
    #[test]
    fn ac_power_is_read_and_written_from_minus_two_gigawatts() {
        for (raw, watts) in [
            ([0xE8, 0x97, 0x35, 0x77], 1000i64),
            ([0x00, 0x00, 0x00, 0x00], -2_000_000_000),
            ([0x00, 0x28, 0x6B, 0xEE], 2_000_000_000),
        ] {
            let mut payload = [0u8; 8];
            payload[..4].copy_from_slice(&raw);
            payload[4..].copy_from_slice(&raw);
            let decoded = Pgn65007::from_payload(&payload).unwrap();
            assert_eq!(decoded.real_power, watts);
            assert_eq!(decoded.apparent_power, watts);

            let mut power = Pgn65007::new();
            power.real_power = watts;
            power.apparent_power = watts;
            assert_eq!(encode(&power).unwrap(), payload, "{watts}");
        }
    }

    #[test]
    fn ac_power_past_the_field_is_refused() {
        for watts in [-2_000_000_001, 2_294_967_296, i64::MIN, i64::MAX] {
            let mut power = Pgn65007::new();
            power.real_power = watts;
            assert!(is_out_of_range(encode(&power), "RealPower"), "{watts}");
        }
    }

    #[test]
    fn not_available_ac_power_keeps_its_raw() {
        let payload = [0xFF; 8];
        let decoded = Pgn65007::from_payload(&payload).unwrap();
        assert_eq!(encode(&decoded).unwrap(), payload);
        for_each_field(descriptor(65007).unwrap(), &payload, |field, reading| {
            assert_eq!(reading.availability, Availability::NotAvailable);
            assert_eq!(decoded.field(field.id), Some(reading.value));
        })
        .unwrap();
    }

    /// Power factor: 2^-14 per unit from -1.
    #[test]
    fn power_factor_is_offset() {
        for (raw, factor) in [
            (0u16, -1.0f32),
            (16_384, 0.0),
            (32_768, 1.0),
            // Not available: 65535 * 2^-14 - 1, still written back unchanged.
            (0xFFFF, 2.999_939),
        ] {
            let mut payload = [0u8; 8];
            payload[4..6].copy_from_slice(&raw.to_le_bytes());
            assert_eq!(
                Pgn65006::from_payload(&payload).unwrap().power_factor,
                factor
            );
            let mut pgn = Pgn65006::new();
            pgn.power_factor = factor;
            assert_eq!(encode(&pgn).unwrap()[4..6], raw.to_le_bytes());
        }
    }

    /// Peukert exponent, byte 6: 0.002 per unit from 1.
    #[test]
    fn peukert_exponent_is_offset() {
        let mut payload = [0u8; 10];
        payload[6] = 100;
        let decoded = Pgn127513::from_payload(&payload).unwrap();
        assert!((decoded.peukert_exponent - 1.2).abs() < 1e-6);

        let mut battery = Pgn127513::new();
        battery.peukert_exponent = 1.2;
        assert_eq!(encode(&battery).unwrap()[6], 100);
        battery.peukert_exponent = 0.9;
        assert!(is_out_of_range(encode(&battery), "PeukertExponent"));
    }

    /// Every offset CANboat 9.1.0 publishes, so that none is dropped silently.
    #[test]
    fn every_canboat_offset_reaches_its_descriptor() {
        let found: Vec<_> = (0..=0x1FFFF)
            .filter_map(descriptor)
            .flat_map(|pgn| pgn.fields.iter().map(move |field| (pgn.id, field)))
            .filter_map(|(pgn, field)| field.offset.map(|offset| (pgn, field, offset)))
            .collect();
        for (pgn, field, offset) in &found {
            assert_eq!(field.is_signed, None, "{pgn} {}", field.id);
            let expected = match field.id {
                "RealPower" | "ApparentPower" | "ReactivePower" => -2_000_000_000,
                "PowerFactor" => -1,
                "PeukertExponent" => 1,
                other => panic!("unexpected offset on {pgn} {other}"),
            };
            assert_eq!(*offset, expected, "{pgn} {}", field.id);
        }
        assert_eq!(found.len(), 33);
    }

    macro_rules! new_encodes {
        ($($pgn:ident),+) => {$(
            assert!(encode(&$pgn::new()).is_ok(), stringify!($pgn));
        )+};
    }

    #[test]
    fn new_stays_encodable_and_means_zero_power() {
        new_encodes!(
            Pgn65006, Pgn65007, Pgn65009, Pgn65010, Pgn65012, Pgn65013, Pgn65015, Pgn65016,
            Pgn65019, Pgn65020, Pgn65022, Pgn65023, Pgn65025, Pgn65026, Pgn65028, Pgn65029,
            Pgn127513
        );
        // 0 W, not the raw 0 that a receiver reads as -2 GW.
        assert_eq!(
            encode(&Pgn65007::new()).unwrap(),
            [0x00, 0x94, 0x35, 0x77, 0x00, 0x94, 0x35, 0x77]
        );
    }
}
