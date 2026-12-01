use super::*;
use crate::protocol::{
    constants::iso_delay::CLAIM_DELAY_MS,
    management::address_claiming::engine::{ClaimEvent, ClaimStatus},
    transport::{can_id::CanId, traits::korri_timer::Clock},
};

struct NoIo;

impl CanBus for NoIo {
    type Error = ();

    async fn send(&mut self, _: &CanFrame) -> Result<(), Self::Error> {
        unreachable!()
    }

    async fn recv(&mut self) -> Result<CanFrame, Self::Error> {
        unreachable!()
    }
}

struct TestClock(u64);

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.0
    }
}

impl KorriTimer for TestClock {
    async fn delay_ms(&mut self, _: u32) {
        unreachable!()
    }
}

fn bam(name_msb: u8, address: u8) -> [CanFrame; 3] {
    [
        CanFrame {
            id: CanId(0x1CEC_FF10),
            data: [0x20, 9, 0, 2, 0xFF, 0xD8, 0xFE, 0],
            len: 8,
        },
        CanFrame {
            id: CanId(0x1CEB_FF10),
            data: [1, 0xEF, 0xCD, 0xAB, 0x90, 0x78, 0x56, 0x34],
            len: 8,
        },
        CanFrame {
            id: CanId(0x1CEB_FF10),
            data: [2, name_msb, address, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            len: 8,
        },
    ]
}

#[test]
fn commanded_address_rx_is_opt_in_and_routes_to_one_exact_name() {
    let claim_delay = u64::from(CLAIM_DELAY_MS);
    for enabled in [false, true] {
        let mut manager = AddressManager::with_controllers(
            NoIo,
            TestClock(0),
            [
                (
                    IsoName::from_raw(0x1234_5678_90AB_CDEF),
                    AddressClaimStrategy::Fixed { preferred: 42 },
                ),
                (
                    IsoName::from_raw(0x1334_5678_90AB_CDEF),
                    AddressClaimStrategy::Fixed { preferred: 43 },
                ),
            ],
        )
        .unwrap();
        if enabled {
            manager = manager.with_commanded_address_rx();
        }
        // Let both initial send deadlines elapse, then acknowledge both sends.
        let waiting = manager.poll_all(None, None, &[None; 2]);
        manager.timer.0 = waiting
            .iter()
            .filter_map(|output| output.wake_at_ms)
            .max()
            .unwrap_or(0);
        let outputs = manager.poll_all(None, None, &[None; 2]);
        for (engine, output) in manager.engines.iter_mut().zip(outputs) {
            assert!(output.tx.is_some());
            engine.tx_sent(manager.timer.0);
        }
        manager.timer.0 += claim_delay;
        let held = manager.poll_all(None, None, &[None; 2]);
        assert_eq!(
            held.map(|output| output.status),
            [ClaimStatus::Claimed(42), ClaimStatus::Claimed(43)]
        );

        for frame in bam(0x11, 80) {
            manager.timer.0 += 50;
            assert_eq!(manager.poll_all(Some(&frame), None, &[None; 2]), held);
        }
        // Software loopback must not assemble a command (nor mix it with bus RX).
        for frame in bam(0x13, 80) {
            manager.timer.0 += 50;
            assert_eq!(manager.poll_all(Some(&frame), Some(0), &[None; 2]), held);
        }
        let [announce, first, last] = bam(0x13, 80);
        for frame in [announce, first] {
            manager.timer.0 += 50;
            assert_eq!(manager.poll_all(Some(&frame), None, &[None; 2]), held);
        }
        manager.timer.0 += 50;
        let started = manager.poll_all(Some(&last), None, &[None; 2]);
        assert_eq!(started[0], held[0]);
        if !enabled {
            assert_eq!(started, held);
            continue;
        }
        assert_eq!(started[1].status, ClaimStatus::Claiming(80));
        assert_eq!(started[1].event, None);
        assert_eq!(started[1].tx.unwrap().id.source_address(), 80);
        manager.engines[1].tx_sent(manager.timer.0);
        manager.timer.0 += claim_delay;
        let confirmed = manager.poll_all(None, None, &[None; 2]);
        assert_eq!(confirmed[0], held[0]);
        assert_eq!(confirmed[1].status, ClaimStatus::Claimed(80));
        assert_eq!(
            confirmed[1].event,
            Some(ClaimEvent::CommandedAddressAcquired(80))
        );
        assert_eq!(manager.poll_all(None, None, &[None; 2])[1].event, None);
    }
}
