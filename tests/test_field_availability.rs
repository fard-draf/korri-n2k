//! Field sentinel availability (`FieldDescriptor::availability` and `string_fix_trimmed`).
use korri_n2k::core::{Availability, FieldDescriptor};
use korri_n2k::infra::codec::engine::{for_each_field, string_fix_trimmed};
use korri_n2k::infra::codec::traits::PgnData;
use korri_n2k::protocol::messages::{descriptor, descriptor_for, Pgn129794};

fn field(pgn: u32, id: &str) -> &'static FieldDescriptor {
    descriptor(pgn)
        .unwrap_or_else(|| panic!("missing descriptor for {pgn}"))
        .fields
        .iter()
        .find(|f| f.id.eq_ignore_ascii_case(id))
        .unwrap_or_else(|| panic!("missing field {id} in PGN {pgn}"))
}

#[test]
fn unsigned_32bit_depth_sentinels() {
    let depth = field(128267, "Depth");
    assert_eq!(
        depth.availability(4_294_967_295),
        Availability::NotAvailable
    );
    assert_eq!(depth.availability(4_294_967_294), Availability::OutOfRange);
    assert_eq!(depth.availability(4_294_967_293), Availability::Reserved);
    assert_eq!(depth.availability(520), Availability::Available);
}

#[test]
fn signed_16bit_offset_sentinels() {
    let offset = field(128267, "Offset");
    assert_eq!(offset.availability(32767), Availability::NotAvailable);
    assert_eq!(offset.availability(32766), Availability::OutOfRange);
    assert_eq!(offset.availability(32765), Availability::Reserved);
    // 0x8000 (-32768) is a valid negative reading, not a sentinel.
    assert_eq!(offset.availability(0x8000), Availability::Available);
}

#[test]
fn lookup_and_exception_sentinels() {
    let dev_lower = field(60928, "DeviceInstanceLower");
    assert_eq!(dev_lower.availability(7), Availability::Available);

    let wind_ref = field(130306, "Reference");
    assert_eq!(wind_ref.availability(7), Availability::NotAvailable);
    assert_eq!(wind_ref.availability(2), Availability::Available);
}

#[test]
fn mmsi_zero_and_all_ones_are_not_available() {
    let user_id = field(129038, "UserId");
    assert_eq!(user_id.availability(0), Availability::NotAvailable);
    assert_eq!(
        user_id.availability(4_294_967_295),
        Availability::NotAvailable
    );
    assert_eq!(user_id.availability(227_123_456), Availability::Available);
}

#[test]
fn min_length_padded_tail_reads_as_not_available() {
    let mut pgn = Pgn129794::new();
    pgn.sequence_id = 42;
    let mut buf = [0u8; 76];
    let len = pgn.to_payload(&mut buf).expect("encode 129794");
    assert_eq!(len, 76);

    let decoded = Pgn129794::from_payload(&buf[..75]).expect("decode 75-byte 129794");
    let seq_desc = field(129794, "SequenceId");
    assert_eq!(
        seq_desc.availability(decoded.sequence_id as u64),
        Availability::NotAvailable
    );
}

#[test]
fn string_fix_trimming_rules() {
    assert_eq!(string_fix_trimmed(b"ABC@@@"), b"ABC");
    assert_eq!(string_fix_trimmed(&[0xFF; 8]), b"");
    assert_eq!(string_fix_trimmed(b"\0trailing"), b"");
    assert_eq!(string_fix_trimmed(b"KORRI\xFF\xFF"), b"KORRI");
}

/// CANboat publishes no sentinel for a 64-bit field: the generator supplies it.
#[test]
fn signed_64bit_gnss_sentinels() {
    for (id, limit) in [
        ("Latitude", 900_000_000_000_000_000),
        ("Longitude", 1_800_000_000_000_000_000),
        ("Altitude", 8_848_000_000i64),
    ] {
        let field = field(129029, id);
        let read = |raw: i64| field.availability(raw as u64);
        assert_eq!(read(i64::MAX), Availability::NotAvailable, "{id}");
        assert_eq!(read(i64::MAX - 1), Availability::OutOfRange, "{id}");
        assert_eq!(read(i64::MAX - 2), Availability::Reserved, "{id}");
        for raw in [i64::MAX - 3, limit, 1, 0, -1, -2, -3, -limit, i64::MIN] {
            assert_eq!(read(raw), Availability::Available, "{id} {raw}");
        }
    }
}

#[test]
fn iso_name_of_all_ones_is_not_available() {
    let name = field(126985, "DataSourceNetworkIdName");
    assert_eq!(name.availability(u64::MAX), Availability::NotAvailable);
    for raw in [u64::MAX - 1, i64::MAX as u64, 0xC078_8C00_2270_95D2, 0] {
        assert_eq!(name.availability(raw), Availability::Available, "{raw:#X}");
    }
}

/// Availability of one field of a whole message.
fn reading(pgn: u32, payload: &[u8], id: &str) -> Availability {
    let mut found = None;
    for_each_field(descriptor_for(pgn, payload).unwrap(), payload, |f, r| {
        if f.id.eq_ignore_ascii_case(id) {
            found = Some(r.availability);
        }
    })
    .unwrap();
    found.unwrap_or_else(|| panic!("no field {id} in PGN {pgn}"))
}

/// Message of a real receiver without a fix (`tests/fixtures`, position anonymised to zero).
#[test]
fn gnss_message_without_a_fix_has_no_altitude() {
    let mut payload = [
        0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F, 0x00, 0xFC, 0x0C, 0xFF, 0x7F, 0xFF, 0x7F,
        0xFF, 0xFF, 0xFF, 0x7F, 0xFF,
    ];
    let altitude = reading(129029, &payload, "Altitude");
    assert_eq!(altitude, Availability::NotAvailable);
    let latitude = reading(129029, &payload, "Latitude");
    assert_eq!(latitude, Availability::Available);

    payload[23..31].copy_from_slice(&12_500_000i64.to_le_bytes());
    let altitude = reading(129029, &payload, "Altitude");
    assert_eq!(altitude, Availability::Available);
}

/// Two messages of the same capture: no source selected, then a real NAME.
#[cfg(feature = "full-pgns")]
#[test]
fn simnet_data_source_without_a_name() {
    let none = [
        0x41, 0x9F, 0xFF, 0x13, 0x01, 0xFE, 0xFF, 0x75, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF,
    ];
    let some = [
        0x41, 0x9F, 0xFF, 0x00, 0x01, 0x0A, 0xFF, 0x04, 0xD2, 0x95, 0x70, 0x22, 0x00, 0x8C, 0x78,
        0xC0, 0xFF,
    ];
    assert_eq!(reading(130840, &none, "Source"), Availability::NotAvailable);
    assert_eq!(reading(130840, &some, "Source"), Availability::Available);
}

/// No reliable rule for these: the format of an alert value even decides what all ones mean.
#[cfg(feature = "full-pgns")]
#[test]
fn unsigned_64bit_numbers_have_no_sentinel() {
    for (pgn, id) in [(126987, "ThresholdLevel"), (126988, "ValueData")] {
        let value = field(pgn, id);
        assert_eq!(value.availability(u64::MAX), Availability::Available);
    }
    // Maretron (137), recording status 0, then both memory fields full of ones.
    let mut recorder = [0xFF; 19];
    recorder[..3].copy_from_slice(&[0x89, 0x98, 0x00]);
    for id in ["MemoryCapacity", "MemoryUsed"] {
        assert_eq!(reading(130833, &recorder, id), Availability::Available);
    }
}
