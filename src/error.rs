//! Error definitions shared across library modules.
//! Each type models a specific failure scenario (CAN ID construction,
//! address management, serialization/deserialization, etc.).
use crate::core::FieldKind;
use thiserror_no_std::Error;

#[derive(Error, Debug)]
/// Errors that can occur while building a 29-bit CAN identifier.
#[non_exhaustive]
pub enum CanIdBuildError {
    /// Provided parameters do not produce a valid identifier.
    #[error("Invalid data")]
    InvalidData,

    /// An addressed PGN (PF < 240) needs a destination, 255 to reach everyone.
    #[error("Addressed PGN without a destination")]
    MissingDestination,

    /// A broadcast PGN (PF ≥ 240) cannot carry a destination.
    #[error("Broadcast PGN with a destination")]
    UnexpectedDestination,

    /// The low byte of an addressed PGN must be zero: the destination takes its place.
    #[error("Addressed PGN with a non-zero low byte")]
    NonZeroPduSpecific,

    /// No payload available to build the frame.
    #[error("Payload is empty: unable to build")]
    EmptyPayload,
}

#[derive(Error, Debug)]
/// Claim failure decided from frame content alone. No I/O, fully reproducible.
#[non_exhaustive]
pub enum ClaimFault {
    /// IsoName and Address Claim Strategy are inconsistents.
    #[error("Inconsistent match between IsoName and Address Claim Strategy")]
    InconsistentStrategy,

    /// Two Controller Applications of the same node share a NAME.
    #[error("Two Controller Applications share a NAME")]
    DuplicateName,

    /// Failed to gather the information required to claim an address.
    #[error("Request address claim error")]
    RequestAddressClaimErr,
}

#[derive(Debug, Error)]
/// Failures while extracting information from a raw CAN frame.
#[non_exhaustive]
pub enum ExtractionError {
    /// The frame does not conform to the NMEA 2000 specification.
    #[error("Invalid incoming N2K frame")]
    InvalidIncomingFrame,

    /// Payload length does not match the PGN descriptor.
    #[error("Invalid data length for PGN")]
    InvalidDataLen,
}

//================================================================================CODEC_ERROR
#[derive(Debug, Error)]
/// Issues encountered while serializing a PGN into a buffer.
#[non_exhaustive]
pub enum SerializationError {
    /// Data does not satisfy the descriptor constraints.
    #[error("Invalid data")]
    InvalidData,

    /// Field length is not an acceptable bit multiple.
    #[error("Invalid field bit length for {field_name}")]
    InvalidFieldBits { field_name: &'static str },

    /// Failed while writing bits into the output buffer.
    #[error("BitWrite error: {err}")]
    BitWriteError { err: BitWriterError },

    /// Field type not supported by the serialization engine.
    #[error("Unsupported field kind")]
    UnsupportedFieldKind,

    /// Expected field was missing from the domain structure.
    #[error("Field {field_id} not found")]
    FieldNotFound { field_id: &'static str },

    /// A numeric value cannot be written to its field: NaN or infinite, or outside
    /// the field once rounded to its resolution (negative for an unsigned field, too
    /// large for its bit width). Also a repetition count past the group's capacity,
    /// reported on its counter field, or on the array when the group has none.
    #[error("Value out of range for field {field_id}")]
    ValueOutOfRange { field_id: &'static str },

    /// Generic conversion error bubbling up from the codec module.
    #[error("Codec Error: {source}")]
    CodecError { source: CodecError },
}

#[derive(Error, Debug)]
/// Errors raised while deserializing a CAN buffer into a PGN structure.
#[non_exhaustive]
pub enum DeserializationError {
    /// Payload size does not match the expected schema.
    #[error("Invalid data length")]
    InvalidDataLength,

    /// Bits read from the buffer cannot be interpreted according to the descriptor.
    #[error("Malformed data")]
    MalformedData,

    /// Field kind not supported by the parser.
    #[error("Unsupported field kind {field_kind:?}")]
    UnsupportedFieldKind { field_kind: FieldKind },

    /// Could not assign value into the target structure.
    #[error("Field assignment failed {desc}")]
    FieldAssignmentFailed { desc: &'static str },

    /// Field descriptor defines an invalid bit length.
    #[error("Invalid field bit length for {field_name}")]
    InvalidFieldBits { field_name: &'static str },

    /// The payload carries more repetitions than the generated array can hold.
    #[error("{count} repetitions of {array_id} exceed the supported maximum of {max}")]
    RepetitionsExceedCapacity {
        array_id: &'static str,
        count: usize,
        max: usize,
    },

    /// Error bubbled up from the generic codec engine.
    #[error("Codec Error: {source}")]
    CodecError { source: CodecError },

    /// Bit-level access on the buffer failed (out of bounds, misalignment…).
    #[error("BitReader error: {err}")]
    BitReaderError { err: BitReaderError },
}

#[derive(Error, Debug)]
/// Shared error abstraction for conversion helpers.
#[non_exhaustive]
pub enum CodecError {
    /// Value type is incompatible with the algorithm.
    #[error("Data type mismatch for {value_kind}, function: {func}")]
    DataTypeMismatch {
        value_kind: &'static str,
        func: &'static str,
    },
}

//==================================================================================SEND_ERROR
#[derive(Debug, Error)]
/// Errors encountered when sending a PGN (build + transmit).
#[non_exhaustive]
pub enum SendPgnError<E: core::fmt::Debug> {
    /// PGN serialization failed. The cause is left out, its text would cost a firmware
    /// kilobytes of flash: `PgnData::to_payload` returns it.
    #[error("Serialization failed")]
    Serialization,

    /// CAN identifier could not be built.
    #[error("Frame build failed: {0:?}")]
    Build(CanIdBuildError),

    /// CAN layer refused or failed to send the frame.
    #[error("CAN bus send error: {0:?}")]
    Send(E),
}

//==================================================================================BITREADER_ERRORS
#[derive(Debug, Error)]
/// Errors raised during bitwise buffer reads.
#[non_exhaustive]
pub enum BitReaderError {
    /// Attempted to read past the end of the buffer.
    #[error("Attempted to read out of bounds -> asked: {asked}, available: {available}")]
    OutOfBounds { asked: usize, available: usize },

    /// Requested more bits than the target type can hold.
    #[error("Cannot read more than {max} bits. Requested: {asked}")]
    TooLongForType { max: u8, asked: u8 },

    /// Cursor is not aligned on a byte boundary when required.
    #[error("Non aligned bit. Cursor: {cursor}")]
    NonAlignedBit { cursor: usize },
}
//==================================================================================BITREADER_ERRORS
#[derive(Debug, Error)]
/// Errors raised during bitwise writes into a buffer.
#[non_exhaustive]
pub enum BitWriterError {
    /// Attempted to write beyond the provided capacity.
    #[error("Attempted to write out of bounds -> asked: {asked}, available: {available}")]
    OutOfBounds { asked: usize, available: usize },

    /// Field is too large for the provided type.
    #[error("Cannot write more than {max} bits. Requested: {asked}")]
    TooLongForType { max: u8, asked: u8 },

    /// Cursor is not aligned on a byte boundary when the operation requires it.
    #[error("Non aligned bit. Cursor: {cursor}")]
    NonAlignedBit { cursor: usize },
}

// These errors cross every `?` in the codec, on targets with 20 KB of RAM.
// A failure here means a variant carries data by value again.
// The limit fits both widths: 40 bytes on a 64-bit host, about 20 on a 32-bit target.
const _: () = assert!(core::mem::size_of::<DeserializationError>() <= 48);
const _: () = assert!(core::mem::size_of::<SerializationError>() <= 48);
