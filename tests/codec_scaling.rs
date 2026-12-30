//! Physical value against raw bytes, each direction on its own: a round trip
//! hides a factor or an offset wrong the same way twice. Expected bytes come from
//! the CANboat layout, never from the encoder.
use korri_n2k::error::SerializationError;
use korri_n2k::infra::codec::traits::PgnData;
use korri_n2k::protocol::messages::*;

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
