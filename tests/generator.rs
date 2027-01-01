//! Compiles the build script's generator as a test, the only way its own unit tests run.
#![allow(dead_code)]

#[path = "../build_core/mod.rs"]
mod build_core;
#[path = "../src/core.rs"]
mod core;

use build_core::{
    domain::Fields, errors::BuildError, gen_pgns::run_pgns_gen, type_helpers::field_offset,
};

fn refused(pgns: &[u32]) -> Vec<u32> {
    let canboat = serde_json::from_str(include_str!("../build_core/var/canboat.json")).unwrap();
    match run_pgns_gen(&canboat, pgns.to_vec()) {
        Ok(_) => vec![],
        Err(BuildError::PgnsNotGenerated { pgns }) => pgns,
        Err(e) => panic!("{e}"),
    }
}

/// Some variants are generated, others refused: the enum would name missing types.
#[test]
fn partially_generated_pgn_is_refused() {
    assert_eq!(refused(&[60928, 126208]), [126208]);
    assert_eq!(refused(&[60928, 130820]), [130820]);
}

#[test]
fn only_unusable_pgns_are_refused() {
    assert!(refused(&[60928, 128267]).is_empty());
    assert_eq!(refused(&[60928, 129792, 99999]), [99999, 129792]);
}

#[test]
fn offset_is_accepted_only_on_numbers_up_to_32_bits() {
    let offset = |kind: &str, bits: u16| {
        let field: Fields = serde_json::from_value(serde_json::json!({
            "Order": 1, "Id": "f", "Name": "F", "FieldType": kind, "BitLength": bits, "Offset": -5
        }))
        .unwrap();
        field_offset(&field)
    };
    assert_eq!(offset("NUMBER", 32).unwrap(), Some(-5));
    for (kind, bits) in [("NUMBER", 64), ("LOOKUP", 8)] {
        assert!(matches!(
            offset(kind, bits),
            Err(BuildError::OffsetErr { .. })
        ));
    }
}
