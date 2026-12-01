//! The scenarios and what the host knows about them. Keep the constants in step with
//! `../firmware/src/lib.rs`.

use crate::oracle::{self, Frame};
use crate::{bus, commanded_address, hil_env::Env};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const DUT_ADDRESS: u8 = 90;
/// Free on the bench (80 and 81 are the example boards). The host injects from it without
/// claiming it: the DUT is the only node that looks at it.
pub const INJECTOR_ADDRESS: u8 = 91;
pub const PGN: u32 = 127_489;
const INJECTOR_ID: u32 = (2 << 26) | (PGN << 8) | INJECTOR_ADDRESS as u32;
pub const PAYLOAD_LEN: usize = 26;
pub const MESSAGE_COUNT: usize = 5;
pub const TX_HOURS_BASE: u32 = 1_000;

/// The payload of injected message `index`, as `injected_payload` in the firmware.
pub fn injected_payload(index: u8) -> Vec<u8> {
    (0..PAYLOAD_LEN)
        .map(|k| (index as usize * 37 + k * 11 + 1) as u8)
        .collect()
}

const DEFAULT_SCENARIOS: [&str; 3] = ["tx_fast_packet", "rx_fast_packet", "rx_fast_packet_edge"];

pub fn select(requested: &[String]) -> Result<Vec<&'static str>, String> {
    if requested.is_empty() {
        return Ok(DEFAULT_SCENARIOS.to_vec());
    }
    let known = [DEFAULT_SCENARIOS.as_slice(), &[commanded_address::SCENARIO]].concat();
    if let Some(unknown) = requested
        .iter()
        .find(|name| !known.contains(&name.as_str()))
    {
        return Err(format!(
            "unknown scenario {unknown}; known: {}",
            known.join(", ")
        ));
    }
    Ok(known
        .into_iter()
        .filter(|name| requested.iter().any(|r| r == name))
        .collect())
}

/// One message the host injects: the shape of its frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Every frame has DLC 8, padded with `FF`.
    Padded,
    /// The last frame holds exactly its bytes (DLC below 8).
    ShortLastExact,
    /// The first frame stops after its two header bytes. Must not be delivered.
    TruncatedFirst,
    /// The last frame is one byte short. Must not be delivered.
    ShortLastTruncated,
    /// The continuations follow the first frame in reverse order.
    Reordered,
}

/// The messages injected for `name`, in order, as (index of `injected_payload`, shape).
/// The firmware expects the ones it must deliver: `EDGE_DELIVERED` in
/// `../../firmware/src/fast_packet_rx.rs`.
pub fn injections(name: &str) -> Vec<(u8, Shape)> {
    match name {
        "rx_fast_packet_edge" => vec![
            (0, Shape::ShortLastExact),
            (1, Shape::TruncatedFirst),
            (2, Shape::ShortLastTruncated),
            (3, Shape::Padded),
            (4, Shape::Reordered),
        ],
        _ => (0..MESSAGE_COUNT as u8)
            .map(|i| (i, Shape::Padded))
            .collect(),
    }
}

/// The frames of one injected message.
fn frames_of(shape: Shape, id: u32, index: u8) -> Vec<Frame> {
    let payload = injected_payload(index);
    match shape {
        Shape::Padded => oracle::fast_packet_frames(id, index % 8, &payload),
        Shape::ShortLastExact => oracle::fast_packet_frames_unpadded(id, index % 8, &payload),
        Shape::TruncatedFirst => {
            oracle::fast_packet_frames_truncated_first(id, index % 8, &payload)
        }
        Shape::ShortLastTruncated => oracle::fast_packet_frames_short_last(id, index % 8, &payload),
        Shape::Reordered => oracle::fast_packet_frames_reordered(id, index % 8, &payload),
    }
}

pub struct Verdict {
    pub firmware: Result<(), String>,
    pub oracle: Result<(), String>,
}

impl Verdict {
    pub fn passed(&self) -> bool {
        self.firmware.is_ok() && self.oracle.is_ok()
    }
}

/// Runs one scenario: capture first, then the firmware, injecting when it asks for it.
pub fn run(name: &str, elf: &Path, env: &Env) -> Result<Verdict, String> {
    let log_path = env.out.join(format!("{name}.rtt.log"));
    let capture = bus::Capture::start(&env.can)?;
    let mut firmware = spawn_firmware(elf, env, &log_path)?;

    let injection = match name {
        commanded_address::SCENARIO => commanded_address::inject(&capture, &mut firmware, env),
        "rx_fast_packet" | "rx_fast_packet_edge" => {
            inject_when_ready(name, &capture, &mut firmware, env)
        }
        _ => Ok(()),
    };
    let status = wait_firmware(&mut firmware);
    std::thread::sleep(Duration::from_millis(300));
    let (frames, capture_result) = capture.stop();
    bus::write_log(&env.out.join(format!("{name}.can.log")), &frames)
        .map_err(|e| format!("cannot write the capture: {e}"))?;

    let firmware_result = match status {
        Some(0) => Ok(()),
        Some(124) | Some(137) => Err(format!(
            "timeout after {} s (see {})",
            env.timeout_s,
            log_path.display()
        )),
        Some(code) => Err(format!("exit code {code} (see {})", log_path.display())),
        None => Err("firmware killed by a signal".to_string()),
    };
    let oracle = match name {
        "tx_fast_packet" => {
            oracle::check_tx(&frames, DUT_ADDRESS, env.expected_messages, TX_HOURS_BASE)
        }
        "rx_fast_packet_edge" => injection.and_then(|()| check_rx_fast_packet_edge(&frames)),
        commanded_address::SCENARIO => {
            injection.and_then(|()| commanded_address::check_capture(&frames))
        }
        _ => injection.and_then(|()| claim_position(&frames).map(|_| ())),
    };
    Ok(Verdict {
        firmware: firmware_result,
        oracle: capture_result.and(oracle),
    })
}

fn check_rx_fast_packet_edge(frames: &[Frame]) -> Result<(), String> {
    let claim = claim_position(frames)?;
    let mut captured = frames.iter().enumerate().filter(|(_, frame)| {
        oracle::source_address(frame.id) == INJECTOR_ADDRESS && oracle::pgn(frame.id) == PGN
    });
    let expected = injections("rx_fast_packet_edge")
        .into_iter()
        .flat_map(|(index, shape)| frames_of(shape, INJECTOR_ID, index));
    for (n, frame) in expected.enumerate() {
        let (position, actual) = captured
            .next()
            .ok_or_else(|| format!("missing injection frame {n}"))?;
        if position < claim {
            return Err("injection frame before the DUT's claim".to_string());
        }
        if actual != &frame {
            return Err(format!(
                "injection frame {n}: captured {actual:02X?}, expected {frame:02X?}"
            ));
        }
    }
    if captured.next().is_some() {
        return Err("extra injection frames in the capture".to_string());
    }
    Ok(())
}

fn claim_position(frames: &[Frame]) -> Result<usize, String> {
    frames
        .iter()
        .position(|f| {
            oracle::source_address(f.id) == DUT_ADDRESS
                && oracle::pgn(f.id) == 60928
                && f.data.len() == 8
        })
        .ok_or_else(|| format!("no address claim from {DUT_ADDRESS}"))
}

fn spawn_firmware(elf: &Path, env: &Env, log_path: &PathBuf) -> Result<Child, String> {
    let log = File::create(log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new("timeout")
        .args(["-k", "5", &env.timeout_s.to_string()])
        .args([
            "probe-rs",
            "run",
            "--non-interactive",
            "--disable-progressbars",
        ])
        .args(["--probe", &env.probe, "--chip", "STM32G431CBUx"])
        .arg(elf)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .spawn()
        .map_err(|e| format!("cannot start probe-rs: {e}"))
}

fn wait_firmware(child: &mut Child) -> Option<i32> {
    child.wait().ok().and_then(|status| status.code())
}

/// Waits for the DUT to claim its address on the bus, then injects the messages.
fn inject_when_ready(
    name: &str,
    capture: &bus::Capture,
    firmware: &mut Child,
    env: &Env,
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if matches!(firmware.try_wait(), Ok(Some(_))) {
            return Err("firmware ended before claiming its address".to_string());
        }
        if claim_position(&capture.snapshot()).is_ok() {
            break;
        }
        if started.elapsed() > Duration::from_secs(env.timeout_s) {
            return Err("the DUT never claimed its address".to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The initial claim starts the 250 ms contention window; allow it to finish.
    std::thread::sleep(Duration::from_millis(300));

    let socket = bus::Injector::open(&env.can)?;
    for (index, shape) in injections(name) {
        for frame in frames_of(shape, INJECTOR_ID, index) {
            socket.send(&frame)?;
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commanded_address_scenario_requires_explicit_selection() {
        assert_eq!(
            select(&[]).unwrap(),
            ["tx_fast_packet", "rx_fast_packet", "rx_fast_packet_edge"]
        );
        assert_eq!(
            select(&["rx_commanded_address".into()]).unwrap(),
            [commanded_address::SCENARIO]
        );
        assert!(select(&["rx_commanded_address_typo".into()]).is_err());
    }

    #[test]
    fn injected_payload_pattern_is_pinned() {
        // Same literals as the firmware pattern: index 1, bytes 0 and 1.
        assert_eq!(&injected_payload(1)[..3], &[38, 49, 60]);
        assert_eq!(injected_payload(0).len(), PAYLOAD_LEN);
    }

    #[test]
    fn rx_scenarios_inject_what_the_firmware_expects() {
        let nominal = injections("rx_fast_packet");
        assert_eq!(nominal.len(), MESSAGE_COUNT);
        assert!(nominal.iter().all(|&(_, shape)| shape == Shape::Padded));

        // Indices 0, 3 and 4 are delivered, 1 and 2 are not: `EDGE_DELIVERED` = [0, 3, 4].
        let edge = injections("rx_fast_packet_edge");
        let indices: Vec<u8> = edge.iter().map(|&(i, _)| i).collect();
        assert_eq!(indices, [0, 1, 2, 3, 4]);
        // A distinct sequence counter each: no message restarts another.
        assert!(indices.iter().all(|&i| i < 8));
    }

    #[test]
    fn check_rx_fast_packet_edge_rejects_missing_or_changed_capture_frames() {
        let mut capture = vec![Frame {
            id: 0x18EE_FF5A,
            data: vec![0; 8],
        }];
        capture.extend(
            injections("rx_fast_packet_edge")
                .into_iter()
                .flat_map(|(index, shape)| frames_of(shape, INJECTOR_ID, index)),
        );
        capture.insert(
            2,
            Frame {
                id: INJECTOR_ID ^ 1,
                data: vec![0; 8],
            },
        );
        check_rx_fast_packet_edge(&capture).unwrap();
        assert!(check_rx_fast_packet_edge(&capture[1..]).is_err());
        let mut late_claim = capture.clone();
        late_claim.swap(0, 1);
        assert!(check_rx_fast_packet_edge(&late_claim).is_err());

        for missing in [6, 13] {
            // truncated first, then truncated last
            let mut incomplete = capture.clone();
            incomplete.remove(missing);
            assert!(
                check_rx_fast_packet_edge(&incomplete).is_err(),
                "missing frame {missing}"
            );
        }
        let mut padded = capture.clone();
        padded[5].data.push(0xFF); // the exact short last frame
        assert!(check_rx_fast_packet_edge(&padded).is_err());
        let mut changed_payload = capture.clone();
        changed_payload[13].data[1] ^= 1;
        assert!(check_rx_fast_packet_edge(&changed_payload).is_err());
        let mut in_order = capture.clone();
        in_order.swap(19, 21); // [0, 3, 2, 1] becomes [0, 1, 2, 3]
        assert!(check_rx_fast_packet_edge(&in_order).is_err());
        capture.push(capture[21].clone());
        assert!(check_rx_fast_packet_edge(&capture).is_err());
    }

    #[test]
    fn edge_injection_pins_headers_and_dlcs_in_order() {
        let headers_and_dlcs: Vec<_> = injections("rx_fast_packet_edge")
            .into_iter()
            .flat_map(|(index, shape)| frames_of(shape, INJECTOR_ID, index))
            .map(|frame| (frame.data[0], frame.data.len()))
            .collect();
        // 26 bytes: 6 + 7 + 7 + 6.
        assert_eq!(
            headers_and_dlcs,
            [
                (0x00, 8),
                (0x01, 8),
                (0x02, 8),
                (0x03, 7),
                (0x20, 2),
                (0x21, 8),
                (0x22, 8),
                (0x23, 8),
                (0x40, 8),
                (0x41, 8),
                (0x42, 8),
                (0x43, 6),
                (0x60, 8),
                (0x61, 8),
                (0x62, 8),
                (0x63, 8),
                (0x80, 8),
                (0x83, 8),
                (0x82, 8),
                (0x81, 8),
            ]
        );
    }
}
