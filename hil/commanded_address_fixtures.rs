//! Fixed fixtures for `rx_commanded_address` on the isolated bench (not a BAM sender).

pub const DUT_NAME: [u8; 8] = [0xA1, 0xB3, 0xBA, 0x1C, 0x01, 0x91, 0x96, 0x40];
pub const PREFERRED: u8 = 90;
pub const ACQUIRED: u8 = 92;
pub const IGNORED: u8 = 93;
pub const LOST: u8 = 94;
pub const RECOVERED: u8 = 95;

pub type WireFrame = (u32, [u8; 8]);

// TP.CM BAM and TP.DT: global destination, injector SA 91, PGN 65240, DLC 8.
const BAM: WireFrame = (0x1CEC_FF5B, [0x20, 9, 0, 2, 0xFF, 0xD8, 0xFE, 0]);
const DT1: WireFrame = (0x1CEB_FF5B, [1, 0xA1, 0xB3, 0xBA, 0x1C, 0x01, 0x91, 0x96]);
pub const ACQUIRE: [WireFrame; 3] = [
    BAM,
    DT1,
    (
        0x1CEB_FF5B,
        [2, 0x40, ACQUIRED, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    ),
];
pub const IGNORE: [WireFrame; 3] = [
    BAM,
    DT1,
    (
        0x1CEB_FF5B,
        [2, 0x40, IGNORED, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    ),
];
pub const LOSE: [WireFrame; 3] = [
    BAM,
    DT1,
    (0x1CEB_FF5B, [2, 0x40, LOST, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
];
pub const RECOVER: [WireFrame; 3] = [
    BAM,
    DT1,
    (
        0x1CEB_FF5B,
        [2, 0x40, RECOVERED, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    ),
];

// Two synthetic competitors, with different NAMEs both lower than the DUT's.
pub const RIVAL_AT_LOST: [WireFrame; 1] = [(
    0x18EE_FF5E,
    [0xA0, 0xB3, 0xBA, 0x1C, 0x01, 0x91, 0x96, 0x40],
)];
pub const RIVAL_AT_PREFERRED: [WireFrame; 1] = [(
    0x18EE_FF5A,
    [0x9F, 0xB3, 0xBA, 0x1C, 0x01, 0x91, 0x96, 0x40],
)];
