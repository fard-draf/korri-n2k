//! Bounded ISO TP BAM reception for the nine-byte Commanded Address only.

use super::can_frame::CanFrame;
use crate::protocol::constants::{addr_mgmt_pgns::COMMAND_ADDR_65240, address};

const TP_CM: u32 = 60_416;
const TP_DT: u32 = 60_160;
const BAM: u8 = 0x20;
const PAYLOAD_LEN: u8 = 9;
const PACKETS: u8 = 2;
const INTER_PACKET_TIMEOUT_MS: u64 = 750;
const COMMAND_PGN: [u8; 4] = COMMAND_ADDR_65240.to_le_bytes();

struct Session {
    source: u8,
    last_ms: u64,
    first: Option<[u8; 7]>,
}

/// One slot on the bus. A valid announcement takes the slot; any subsequent
/// global TP.CM from that source invalidates it, even for another PGN.
#[derive(Default)]
pub(crate) struct CommandedAddressRx(Option<Session>);

impl CommandedAddressRx {
    pub(crate) fn process_frame(&mut self, now_ms: u64, frame: &CanFrame) -> Option<[u8; 9]> {
        let source = frame.id.source_address();
        if frame.id.destination() != Some(address::GLOBAL) || !address::is_claimable(source) {
            return None;
        }

        let same_source = self
            .0
            .as_ref()
            .is_some_and(|session| session.source == source);
        let full_frame = frame.len == frame.data.len();
        match frame.id.pgn() {
            TP_CM => {
                if same_source {
                    self.0 = None;
                }
                let [pgn_lo, pgn_mid, pgn_hi, _] = COMMAND_PGN;
                if full_frame
                    && frame.data == [BAM, PAYLOAD_LEN, 0, PACKETS, 0xFF, pgn_lo, pgn_mid, pgn_hi]
                {
                    self.0 = Some(Session {
                        source,
                        last_ms: now_ms,
                        first: None,
                    });
                }
                None
            }
            TP_DT if same_source => {
                let mut session = self.0.take()?;
                if !full_frame || now_ms.saturating_sub(session.last_ms) > INTER_PACKET_TIMEOUT_MS {
                    return None;
                }
                let [sequence, bytes @ ..] = frame.data;
                match (sequence, session.first) {
                    (1, None) => {
                        session.first = Some(bytes);
                        session.last_ms = now_ms;
                        self.0 = Some(session);
                        None
                    }
                    (2, Some([a, b, c, d, e, f, g])) => {
                        let [h, address, ..] = bytes;
                        Some([a, b, c, d, e, f, g, h, address])
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
