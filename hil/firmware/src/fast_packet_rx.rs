//! Fast Packet RX verdicts, independent of the bench clock and I/O.

use korri_n2k::protocol::transport::{
    can_frame::CanFrame,
    fast_packet::{
        self,
        assembler::{FastPacketAssembler, ProcessResult},
    },
};

pub const PAYLOAD_LEN: usize = 26;
pub const EDGE_DELIVERED: [u8; 3] = [0, 3, 4];

// Keep in step with `injections` in ../../host/src/scenario.rs.
const EDGE_HEADERS: [u8; 20] = [
    0x00, 0x01, 0x02, 0x03, // exact short last
    0x20, 0x21, 0x22, 0x23, // truncated first
    0x40, 0x41, 0x42, 0x43, // truncated last
    0x60, 0x61, 0x62, 0x63, // padded
    0x80, 0x83, 0x82, 0x81, // reordered
];

/// Payload the host injects as message `index`.
pub fn injected_payload(index: u8) -> [u8; PAYLOAD_LEN] {
    core::array::from_fn(|k| (index as usize * 37 + k * 11 + 1) as u8)
}

pub(crate) struct RxCheck<'a> {
    // Messages are serial. The next opener reclaims the sole slot if the
    // truncated last frame missed an expired session instead of dropping a live one.
    assembler: FastPacketAssembler<1>,
    expected: &'a [u8],
    edge_frame: Option<usize>,
    pub(crate) delivered: usize,
}

impl<'a> RxCheck<'a> {
    pub(crate) fn new(expected: &'a [u8]) -> Self {
        Self {
            assembler: FastPacketAssembler::with_pool(fast_packet::FAST_PACKET_PGNS),
            expected,
            edge_frame: None,
            delivered: 0,
        }
    }

    pub(crate) fn edge() -> Self {
        Self {
            edge_frame: Some(0),
            ..Self::new(&EDGE_DELIVERED)
        }
    }

    pub(crate) fn check(&mut self, now_ms: u64, frame: &CanFrame) -> Result<bool, &'static str> {
        let data = frame.data.get(..frame.len).ok_or("invalid CAN DLC")?;
        let result = self.assembler.process_frame(now_ms, frame.id, data);
        if let Some(step) = &mut self.edge_frame {
            if self.assembler.expired_sessions() != 0 {
                return Err("expired Fast Packet session");
            }
            check_edge_frame(*step, data, &result)?;
            *step += 1;
        }

        if let ProcessResult::MessageComplete(message) = result {
            let Some(&expected) = self.expected.get(self.delivered) else {
                return Err("unexpected extra message");
            };
            if message.len != PAYLOAD_LEN
                || message.payload[..PAYLOAD_LEN] != injected_payload(expected)
            {
                return Err("corrupt or unexpected message");
            }
            self.delivered += 1;
        }
        Ok(self.delivered == self.expected.len())
    }
}

fn check_edge_frame(step: usize, data: &[u8], result: &ProcessResult) -> Result<(), &'static str> {
    let Some(&header) = EDGE_HEADERS.get(step) else {
        return Err("unexpected extra edge frame");
    };
    let dlc = match header {
        0x03 => 7,
        0x20 => 2,
        0x43 => 6,
        _ => 8,
    };
    if data.first() != Some(&header)
        || data.len() != dlc
        || (header & 0x1F == 0 && data.get(1) != Some(&(PAYLOAD_LEN as u8)))
    {
        return Err("missing or unexpected edge frame");
    }

    let correct = match header {
        0x20..=0x23 | 0x43 => matches!(result, ProcessResult::Ignored),
        0x03 | 0x63 | 0x81 => matches!(result, ProcessResult::MessageComplete(_)),
        _ => matches!(result, ProcessResult::FragmentConsumed),
    };
    if correct {
        Ok(())
    } else {
        Err("unexpected edge frame outcome")
    }
}
