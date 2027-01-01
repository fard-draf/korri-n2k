//! Defines the "data contract" between `build.rs` (the scribe) and
//! the serialization/deserialization engine (the interpreter).
//!
//! `build.rs` generates static descriptors that implement this contract.
//! The `engine.rs` module consumes those descriptors to parse or build binary payloads.

// Types in this module are primarily used by generated code.
#![allow(dead_code)]
#![allow(clippy::large_enum_variant)]
// Maximum payload size for PgnBytes. 223 bytes + safety margin.
pub const MAX_PGN_BYTES: usize = 230;

/// Semantic type of a field within a PGN.
/// Mirrors the `FieldType` entries found in `canboat.json`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FieldKind {
    /// Signed or unsigned integer; `is_signed` carries the distinction.
    Number,
    /// Floating-point value.
    Float,
    /// Value is an index into a dedicated enumeration.
    Lookup,
    /// Lookup resolved through another field's value.
    IndirectLookup,
    /// Bitfield where each individual bit is a flag.
    BitLookup,
    /// Encodes the Parameter Group Number controlling interactions (e.g. 126208, 130060, 59904…).
    Pgn,
    /// Date stored as a day count since Unix epoch (1970-01-01). 16 bits.
    Date,
    /// Time since midnight UTC. Resolution 0.0001 s. 32 bits.
    Time,
    /// Duration in seconds. Resolution depends on the source (16 or 32 bits).
    Duration,
    /// Maritime Mobile Service Identity. 32-bit unique identifier.
    Mmsi,
    /// Decimal string (BCD encoded).
    Decimal,
    /// Fixed-length ASCII string.
    StringFix,
    /// Variable-length string prefixed by a length byte and terminated by `\0`.
    StringLz,
    /// Variable-length string prefixed by length and encoding bytes (0 = Unicode, 1 = ASCII).
    StringLau,
    /// Raw binary block; length may be fixed or fill the remaining PGN space.
    Binary,
    /// Reserved bits to ignore at read time and set to `1` when writing.
    Reserved,
    /// Reserved block padded with zeros during writes (e.g. 129794 – AIS Class A Position Report).
    Spare,
    /// 64-bit field describing the device identity.
    /// (PGN 60928 – "ISO Address Claim") transports this unique `ISO_NAME`.
    IsoName,
    /// Placeholder for field types not supported yet.
    Unimplemented,
    // DYNAMIC_FIELD_KEY
    // DYNAMIC_FIELD_LENGTH
    // DYNAMIC_FIELD_VALUE
    // VARIABLE
    // FIELD_INDEX
}

/// Whether a scaled field can be held in an `f32` and still quantize back to its raw.
///
/// `raw * resolution` is rounded to 24 significant bits, which moves it by up to
/// `|raw| / 2^24` raw units. The raw is recovered only while that stays under half
/// a unit, so `|raw| <= 2^23`: up to 23 bits, or 24 bits when signed. An unsigned
/// 24-bit field reaches `0xFFFFFF` (its "not available" raw) and needs an `f64`,
/// unless its resolution is a power of two: the product then only moves the
/// exponent and stays exact.
/// An offset is not taken into account: CANboat has none on a scaled field over 16
/// bits, where the `f32` keeps enough room for it.
/// The engine and the generator both decide the Rust type with this function, from
/// the same resolution.
pub const fn scaled_value_fits_f32(bits: u32, signed: bool, resolution: f64) -> bool {
    // shortcut: a power-of-two resolution is assumed in `f32` range, as every CANboat one.
    let bits_of_resolution = resolution.to_bits();
    let exponent = (bits_of_resolution >> 52) & 0x7FF;
    let is_power_of_two =
        bits_of_resolution & 0x000F_FFFF_FFFF_FFFF == 0 && exponent != 0 && exponent != 0x7FF;
    bits >= 1 && (bits < 24 || (bits == 24 && (signed || is_power_of_two)))
}

/// Descriptor for a single PGN field.
#[derive(Debug)]
pub struct FieldDescriptor {
    /// 1. Field identifier.
    pub id: &'static str,
    /// 2. Human-readable name.
    pub name: &'static str,
    /// 3. Semantic type for the field.
    pub kind: FieldKind,
    /// 4. Field bit length.
    pub bits_length: Option<u32>,
    /// 5. Bit length for variable fields.
    pub bits_length_var: Option<u32>,
    /// 6. Absolute bit offset for the first bit.
    pub bits_offset: Option<u32>,
    /// 7. Whether the raw value is two's complement.
    ///
    /// Generated as `None`, and ignored, with an `offset`: the raw is then unsigned, even though the physical value may be negative.
    pub is_signed: Option<bool>,
    /// 8. Resolution factor to apply, when relevant.
    ///
    /// Physical values are computed in `f64`. A field scaled over more than 53 bits (129029 at 1e-16) does not
    /// give every raw back: near 90 degrees an `f64` steps by about 142 units.
    pub resolution: Option<f64>,
    /// Added to the scaled raw, in physical units (CANboat `Offset`). Only for a
    /// `Number` of at most 32 bits, whose raw is then read as unsigned.
    pub offset: Option<i32>,
    /// 9. Direct lookup enumeration identifier.
    pub enum_direct_name: Option<&'static str>,
    /// 10. Indirect lookup identifier.
    pub enum_indirect_name: Option<&'static str>,
    /// 11. Order index among indirect fields.
    pub enum_indirect_field_order: Option<u16>,
    /// 12. Physical unit (e.g. "m/s", "deg", "meters").
    pub physical_unit: Option<&'static str>,
    /// 13. Physical quantity (e.g. "GEOGRAPHICAL_LATITUDE", "SPEED").
    pub physical_qtity: Option<&'static str>,
    /// Raw value meaning "data not available" (CANboat `UnknownValue`).
    ///
    /// CANboat publishes none of these three values for a 64-bit field. The generator supplies
    /// them for signed numbers, and this one alone for an ISO NAME, as `-1`: `u64::MAX`.
    pub unknown_value: Option<i64>,
    /// Raw value meaning "out of range" (CANboat `OutOfRangeValue`).
    pub out_of_range_value: Option<i64>,
    /// Raw value meaning "reserved" (CANboat `ReservedValue`).
    pub reserved_value: Option<i64>,
}

/// Availability of a decoded field value according to its CANboat sentinels.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Availability {
    Available,
    NotAvailable,
    OutOfRange,
    Reserved,
}

impl FieldDescriptor {
    /// Compares the raw on-wire value against this field's CANboat sentinels.
    /// `raw` is the unsigned bit pattern as read; signed fields are
    /// sign-extended before the comparison when a negative sentinel is used.
    pub fn availability(&self, raw: u64) -> Availability {
        if self.kind == FieldKind::Mmsi && raw == 0 {
            return Availability::NotAvailable;
        }
        let raw_i64 = raw as i64;
        let matches = |sentinel: Option<i64>| match sentinel {
            Some(s) if s == raw_i64 => true,
            Some(s) if s < 0 && self.is_signed == Some(true) => {
                let bits = self.bits_length.unwrap_or(0) as u8;
                let signed = if bits > 0 && bits < 64 && (raw & (1u64 << (bits - 1))) != 0 {
                    (raw | (u64::MAX << bits)) as i64
                } else {
                    raw_i64
                };
                s == signed
            }
            _ => false,
        };
        if matches(self.unknown_value) {
            Availability::NotAvailable
        } else if matches(self.out_of_range_value) {
            Availability::OutOfRange
        } else if matches(self.reserved_value) {
            Availability::Reserved
        } else {
            Availability::Available
        }
    }
}

/// Describes a repeating field set within a PGN.
///
/// Some NMEA 2000 PGNs contain groups of fields that repeat a variable number of times
/// (for example GNSS satellites or differential reference stations). they are identified in
/// `canboat.json` with the attributes:
/// - `RepeatingFieldSetNSize`: number of consecutive fields in the group
/// - `RepeatingFieldSetNStartField`: index of the first field
/// - `RepeatingFieldSetNCountField`: index of the field storing the repetition count
///
/// **Example:** PGN 129540 (GNSS Sats in View)
/// ```text
/// Field 4 (satsInView) = counter → number of satellites
/// Fields 5-11 (prn, elevation, azimuth, snr…) = repeating group
/// → If satsInView = 5, fields 5-11 repeat five times
/// ```
#[derive(Debug)]
pub struct RepeatingFieldSet {
    /// Identifier of the repeating array in snake_case.
    ///
    /// Used by the `FieldAccess` trait when retrieving the array with
    /// `repetitive_field()` and `repetitive_field_mut()`.
    ///
    /// **Example:** `"reference_station_types"`, `"prns"`
    pub array_id: &'static str,

    /// Index of the field that stores the repetition counter.
    ///
    /// This field must appear BEFORE the first repeating field.
    /// Its value determines how many times the group repeats.
    ///
    /// **Note:** `None` means the repetitions depend on the payload length (rare case, e.g. PGN 126464).
    pub count_field_index: Option<usize>,

    /// Index of the first field in the repeating group (0-based).
    ///
    /// The `size` fields starting from this index form the group.
    pub start_field_index: usize,

    /// Number of consecutive fields inside the repeating group.
    ///
    /// They are read/written sequentially for each iteration.
    pub size: usize,

    /// Maximum number of allowed repetitions.
    ///
    /// Determined by:
    /// - NMEA 2000 specification constraints (e.g. max sixteen satellites)
    /// - Fast Packet payload limit (223 bytes)
    /// - Static analysis performed by the code generator
    ///
    /// **Usage:** determines the array size in the generated Rust structure.
    ///
    /// Capped at 32 by the generator. A payload announcing more repetitions
    /// is rejected (`DeserializationError::RepetitionsExceedCapacity`), never truncated.
    pub max_repetitions: usize,
}

/// Descriptor for an entire PGN layout.
#[derive(Debug)]
pub struct PgnDescriptor {
    /// 1. PGN identifier.
    pub id: u32,
    /// 2. PGN name (diagnostics).
    pub name: &'static str,
    /// 3. User-facing description.
    pub description: &'static str,
    /// 4. Message priority.
    pub priority: Option<u8>,
    /// 5. Whether the message is Fast Packet or Single Frame.
    pub fastpacket: bool,
    /// 6. Payload length in bytes (if fixed).
    pub length: Option<u16>,
    /// 6b. Shortest payload accepted: devices built against an older layout
    /// stop before the trailing fields CANboat added since.
    pub min_length: Option<u16>,
    /// 7. Number of field descriptors.
    pub field_count: Option<u8>,
    /// 8. Transmission interval.
    pub trans_interval: Option<u16>,
    /// 9. Whether the transmission interval is irregular.
    pub trans_irregular: Option<bool>,
    /// 10. Ordered list of field descriptors.
    pub fields: &'static [FieldDescriptor],
    /// 11. Repeating field sets (can be empty).
    ///
    /// A PGN may define up to three different repeating groups (RepeatingFieldSet1..3).
    pub repeating_field_sets: &'static [RepeatingFieldSet],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PgnBytes {
    pub len: usize,
    pub data: [u8; MAX_PGN_BYTES],
}

impl Default for PgnBytes {
    fn default() -> Self {
        Self {
            len: 0,
            data: [0; MAX_PGN_BYTES],
        }
    }
}

impl PgnBytes {
    /// Create an empty buffer.
    pub const fn new() -> Self {
        Self {
            len: 0,
            data: [0; MAX_PGN_BYTES],
        }
    }

    /// Number of valid bytes stored.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Checks whether the buffer is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reset the buffer.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Copy bytes into the buffer and update `len`.
    #[inline]
    pub fn copy_from_slice(&mut self, slice: &[u8]) {
        let clamped = slice.len().min(MAX_PGN_BYTES);
        self.data[..clamped].copy_from_slice(&slice[..clamped]);
        self.len = clamped;
    }

    /// Immutable view over the populated bytes.
    ///
    /// `len` is a public field: a value past the 230-byte buffer is clamped to it
    /// rather than indexed. The codec refuses such a value when writing.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.data[..self.len.min(MAX_PGN_BYTES)]
    }

    /// Mutable view over the populated bytes (clamped like [`Self::as_slice`]).
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.data[..self.len.min(MAX_PGN_BYTES)]
    }
}

// The lint suggests Box, but this crate has no alloc. The inline buffer is intended.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum PgnValue {
    U64(u64),
    U32(u32),
    U16(u16),
    U8(u8),
    I64(i64),
    I32(i32),
    I16(i16),
    I8(i8),
    F64(f64),
    F32(f32),
    Bytes(PgnBytes),
    Ignored,
}

impl PgnValue {
    /// Name of the variant, for diagnostics without copying the value.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::U64(_) => "U64",
            Self::U32(_) => "U32",
            Self::U16(_) => "U16",
            Self::U8(_) => "U8",
            Self::I64(_) => "I64",
            Self::I32(_) => "I32",
            Self::I16(_) => "I16",
            Self::I8(_) => "I8",
            Self::F64(_) => "F64",
            Self::F32(_) => "F32",
            Self::Bytes(_) => "Bytes",
            Self::Ignored => "Ignored",
        }
    }
}
