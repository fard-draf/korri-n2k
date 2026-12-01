//! Orchestration and independent wire oracle for the fixed Commanded Address bench.

#[path = "../../commanded_address_fixtures.rs"]
mod fixtures;

use crate::bus::{Capture, Injector};
use crate::hil_env::Env;
use crate::oracle::{pgn, source_address, Frame};
use fixtures::*;
use std::process::Child;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const SCENARIO: &str = "rx_commanded_address";
const NULL_ADDRESS: u8 = 254;
const STAGE_TIMEOUT: Duration = Duration::from_secs(1);

pub fn inject(capture: &Capture, firmware: &mut Child, env: &Env) -> Result<(), String> {
    // Do not open the injector until the exact firmware NAME claims its initial address.
    let preferred = wait_for_claim(
        capture,
        firmware,
        PREFERRED,
        0,
        Duration::from_secs(env.timeout_s),
    )?;
    let socket = Injector::open(&env.can)?;
    sleep(Duration::from_millis(350)); // initial contention window

    send_fixture(&socket, &ACQUIRE)?;
    let acquired = wait_for_claim(capture, firmware, ACQUIRED, preferred + 1, STAGE_TIMEOUT)?;
    send_fixture(&socket, &IGNORE)?; // the last TP.DT must arrive in the 250 ms window
    sleep(Duration::from_millis(500)); // includes the DUT's no-replay observation

    send_fixture(&socket, &LOSE)?;
    let lost = wait_for_claim(capture, firmware, LOST, acquired + 1, STAGE_TIMEOUT)?;
    send_fixture(&socket, &RIVAL_AT_LOST)?;
    let fallback = wait_for_claim(capture, firmware, PREFERRED, lost + 1, STAGE_TIMEOUT)?;
    sleep(Duration::from_millis(350)); // let the fallback acquire without notification
    send_fixture(&socket, &RIVAL_AT_PREFERRED)?;
    wait_for_claim(capture, firmware, NULL_ADDRESS, fallback + 1, STAGE_TIMEOUT)?;

    send_fixture(&socket, &RECOVER)
}

fn send_fixture(socket: &Injector, fixture: &[WireFrame]) -> Result<(), String> {
    for (i, &entry) in fixture.iter().enumerate() {
        if i != 0 {
            sleep(Duration::from_millis(60)); // BAM inter-frame spacing
        }
        socket.send(&frame(entry))?;
    }
    Ok(())
}

fn wait_for_claim(
    capture: &Capture,
    firmware: &mut Child,
    address: u8,
    from: usize,
    timeout: Duration,
) -> Result<usize, String> {
    let started = Instant::now();
    let expected = frame(dut_claim(address));
    while started.elapsed() < timeout {
        if firmware.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Err(format!(
                "firmware ended before fixture claim at SA {address}"
            ));
        }
        if let Some(position) = claim_position(&capture.snapshot(), from, &expected) {
            return Ok(position);
        }
        sleep(Duration::from_millis(2));
    }
    Err(format!(
        "timed out waiting for fixture claim at SA {address}"
    ))
}

fn claim_position(frames: &[Frame], from: usize, expected: &Frame) -> Option<usize> {
    frames
        .iter()
        .enumerate()
        .skip(from)
        .find_map(|(i, actual)| (actual == expected).then_some(i))
}

fn dut_claim(address: u8) -> WireFrame {
    (0x18EE_FF00 | u32::from(address), DUT_NAME)
}

fn frame((id, data): WireFrame) -> Frame {
    Frame {
        id,
        data: data.to_vec(),
    }
}

fn expected_capture() -> impl Iterator<Item = Frame> {
    [dut_claim(PREFERRED)]
        .into_iter()
        .chain(ACQUIRE)
        .chain([dut_claim(ACQUIRED)])
        .chain(IGNORE)
        .chain(LOSE)
        .chain([dut_claim(LOST)])
        .chain(RIVAL_AT_LOST)
        .chain([dut_claim(PREFERRED)])
        .chain(RIVAL_AT_PREFERRED)
        .chain([dut_claim(NULL_ADDRESS)])
        .chain(RECOVER)
        .chain([dut_claim(RECOVERED)])
        .map(frame)
}

pub fn check_capture(frames: &[Frame]) -> Result<(), String> {
    let mut actual = frames.iter().filter(|f| {
        let source = source_address(f.id);
        match pgn(f.id) {
            60_416 | 60_160 => source == 91,
            60_928 => {
                f.data == DUT_NAME
                    || matches!(
                        source,
                        PREFERRED | ACQUIRED | IGNORED | LOST | RECOVERED | NULL_ADDRESS
                    )
            }
            _ => false,
        }
    });
    for (i, expected) in expected_capture().enumerate() {
        match actual.next() {
            Some(found) if found == &expected => (),
            found => {
                return Err(format!(
                    "fixture frame {i}: expected {expected:02X?}, got {found:02X?}"
                ))
            }
        }
    }
    if let Some(extra) = actual.next() {
        return Err(format!("unexpected fixture frame: {extra:02X?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commanded_address_readiness_requires_exact_test_firmware_claim() {
        let expected = frame(dut_claim(PREFERRED));
        let mut wrong_name = expected.clone();
        wrong_name.data[0] ^= 1;
        let mut short = expected.clone();
        short.data.pop();
        let mut directed = expected.clone();
        directed.id ^= 0x100;
        let mut capture = vec![wrong_name, short, directed];
        assert_eq!(claim_position(&capture, 0, &expected), None);
        capture.push(expected.clone());
        assert_eq!(claim_position(&capture, 0, &expected), Some(3));
        assert_eq!(claim_position(&capture, 4, &expected), None);
    }

    #[test]
    fn commanded_address_capture_requires_every_frame_in_order_and_rejects_replay() {
        let valid: Vec<_> = expected_capture().collect();
        check_capture(&valid).unwrap();
        assert_eq!(
            valid
                .iter()
                .enumerate()
                .filter(|(_, f)| pgn(f.id) == 60_928)
                .map(|(i, f)| (i, source_address(f.id), f.data[0]))
                .collect::<Vec<_>>(),
            [
                (0, 90, 0xA1),
                (4, 92, 0xA1),
                (11, 94, 0xA1),
                (12, 94, 0xA0),
                (13, 90, 0xA1),
                (14, 90, 0x9F),
                (15, 254, 0xA1),
                (19, 95, 0xA1)
            ]
        );
        for i in 0..valid.len() {
            let mut missing = valid.clone();
            missing.remove(i);
            assert!(check_capture(&missing).is_err(), "missing frame {i}");
            let mut changed = valid.clone();
            changed[i].data[0] ^= 1;
            assert!(check_capture(&changed).is_err(), "wrong NAME/bytes at {i}");
            let mut short = valid.clone();
            short[i].data.pop();
            assert!(check_capture(&short).is_err(), "short DLC at {i}");
        }
        let mut early_fallback = valid.clone();
        early_fallback.swap(12, 13); // competitor must precede fallback
        assert!(check_capture(&early_fallback).is_err());
        let mut replayed = valid.clone();
        replayed.insert(8, frame(dut_claim(IGNORED)));
        assert!(check_capture(&replayed).is_err());
        let mut retry_before_recovery = valid;
        retry_before_recovery.insert(16, frame(dut_claim(PREFERRED)));
        assert!(check_capture(&retry_before_recovery).is_err());
    }

    #[test]
    fn commanded_address_fixtures_pin_bam_header_and_little_endian_target() {
        for (command, address) in [(ACQUIRE, 92), (IGNORE, 93), (LOSE, 94), (RECOVER, 95)] {
            assert_eq!(
                command[0],
                (0x1CEC_FF5B, [0x20, 9, 0, 2, 0xFF, 0xD8, 0xFE, 0])
            );
            assert_eq!(command[1].0, 0x1CEB_FF5B);
            assert_eq!(command[1].1[0], 1);
            assert_eq!(command[1].1[1..], DUT_NAME[..7]);
            assert_eq!(
                command[2],
                (
                    0x1CEB_FF5B,
                    [2, DUT_NAME[7], address, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
                )
            );
        }
        assert_eq!(u64::from_le_bytes(DUT_NAME), 0x4096_9101_1CBA_B3A1);
        for [(id, name)] in [RIVAL_AT_LOST, RIVAL_AT_PREFERRED] {
            assert!(matches!(id, 0x18EE_FF5E | 0x18EE_FF5A));
            assert!(u64::from_le_bytes(name) < u64::from_le_bytes(DUT_NAME));
        }
    }
}
