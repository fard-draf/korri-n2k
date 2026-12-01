# Hardware-in-the-loop bench

A local bench, not run by GitHub CI: two STM32G431 boards, each connected to its own debug
probe, share the host's `can0` bus. Both boards have passed the `tx_fast_packet` and `rx_fast_packet` scenarios;
both also passed `rx_fast_packet_edge` on 2026-12-01 at `7bd4058`, with separate J-Link and WCH-Link runs
and matching firmware and host verdicts.
Each `just hil` invocation selects one board as the device under test (DUT), flashes it and
checks the result twice: the firmware's own verdict and an oracle on the frames captured on
`can0`. The two boards are tested in separate runs, not as a simultaneous transmitter/receiver pair.

> **It transmits on the real bus.** The DUT initially claims address 90, and the host
> injects frames from address 91. The dedicated Commanded Address scenario also moves the
> DUT and injects competing claims. Every other node sees this traffic. Use only the isolated
> bench, never a bus that carries a vessel's equipment.

## Prerequisites

- `just` >= 1.44.0, `probe-rs` (0.32 tested), `ip`, `timeout`, and the toolchain of `hil/firmware/rust-toolchain.toml`
  (Rust 1.96.0 with `thumbv7em-none-eabihf`).
- Two STM32G431CB boards with their CAN transceivers on `can0`'s bus, each connected to a
  debug probe supported by `probe-rs`. A single board and its probe suffice for an individual run.
- `can0` brought up by you, at **250000 bit/s**, UP and ERROR-ACTIVE. The bench never changes it
  and never uses `sudo`:

  ```sh
  ip -details link show can0    # must say: UP, can state ERROR-ACTIVE, bitrate 250000
  ```

## Variables

| Variable | Default | Meaning |
|---|---|---|
| `KORRI_HIL_PROBE` | none, required | Probe selector as printed by `probe-rs list` (`VID:PID:SERIAL`). It picks the DUT among the probes plugged in. |
| `KORRI_HIL_CAN` | `can0` | SocketCAN interface. |
| `KORRI_HIL_OUT` | `$TMPDIR/korri-hil` | Where RTT logs (`<scenario>.rtt.log`), captures (`<scenario>.can.log`) and, unless `CARGO_TARGET_DIR` is set, the firmware build go. |
| `KORRI_HIL_TIMEOUT_S` | 90 | Positive limit for the firmware process, flashing included; a forced stop may take 5 s more. SocketCAN writes have a separate 100 ms timeout per frame. |
| `DEFMT_LOG` | `error` | Firmware log level at build time; set `info` to include readiness, received messages and PASS traces. |
| `KORRI_HIL_EXPECTED_MESSAGES` | 5 | Positive number of messages the `tx_fast_packet` oracle expects. A wrong value makes the bench fail, which shows the verdict is not rubber-stamped. |

## Use

```sh
export KORRI_HIL_PROBE=<VID:PID:SERIAL>
export DEFMT_LOG=info        # include informative firmware RTT logs
just hil                    # the three default Fast Packet scenarios
just hil tx_fast_packet     # one scenario
just check                  # `just ci`, then `just hil`, before a PR
```

To test both boards, run them sequentially with their respective probe selectors from
`probe-rs list`. Use separate output directories to preserve both sets of results:

```sh
KORRI_HIL_PROBE=<BOARD_A_PROBE_SELECTOR> KORRI_HIL_OUT=./hil-results/board-a just hil
KORRI_HIL_PROBE=<BOARD_B_PROBE_SELECTOR> KORRI_HIL_OUT=./hil-results/board-b just hil
```

Do not run both DUTs simultaneously: the test firmware uses the same fixed address 90.

Exit codes of `just hil`: **0** every scenario passed; **1** a scenario failed (firmware
verdict, timeout or oracle), configuration is invalid, or the firmware did not build;
**77** the bench is absent (probe variable
unset, probe not listed, `can0` missing, down, not ERROR-ACTIVE or not at 250 kbit/s). In the
last case nothing was flashed and nothing was sent. Invalid numbers or empty optional variables
are rejected before preflight, even when the probe is not configured.

## Scenarios

Each firmware initially claims address 90, runs, then ends the debug session with a
semihosting exit (0 pass, 1 fail).

| Scenario | DUT | Host oracle |
|---|---|---|
| `tx_fast_packet` | Sends five Engine Parameters, Dynamic (127489, 26 bytes, Fast Packet) every 100 ms. | Reassembles the frames of address 90 byte by byte, independently of the library: DLC 8, `FF` padding, frame indices, sequence counter (+1 per message), announced length, all 26 payload bytes (zero defaults except the reserved `FF` byte and engine hours 1000…1004), plus the address claim before the first emission. |
| `rx_fast_packet` | Reassembles with the library the five messages the host injects. Exit 0 if all arrive intact and in order within 20 s. | The DUT's claim is seen, then the host injects five 127489 messages from address 91 (never claimed) once the DUT is ready. |
| `rx_fast_packet_edge` | Within 20 s, checks that the expected fragments reach the assembler, the truncated frames are rejected rather than missed or expired, and only messages 0, 3 and 4 reach the application intact and in order. | Checks the DUT's claim precedes all 20 injected frames and compares the captured identifiers, order, DLC and bytes against the five expected 127489 messages from address 91. |

`rx_fast_packet_edge` injects (0) an exact short last frame (DLC 7, not padded),
(1) a first frame cut after its two header bytes, (2) a last frame one byte short
(DLC 6), (3) a padded message and (4) a message with continuations in reverse order.
The DUT checks the sequence/index and DLC of each frame and the assembler's outcome.
In case 2 the first three fragments must be consumed; the next message opens the sole
session slot and reveals if the previous session had expired instead of being dropped
by the truncated continuation. The capture check alone does not prove DUT reception.

The Fast Packet oracle filters other traffic by source address. Before the HIL tests, the two
boards ran continuous publishers at addresses 80 and 81; flashing the test firmware replaces
those images. Each scenario ends after its checks, so a silent bus after both boards have
finished is normal. The scenarios use the host as the DUT's peer, not the other STM32.

### Opt-in Commanded Address RX

Run `rx_commanded_address` explicitly; neither `just hil` without arguments nor `just check`
runs it. Select one STM32G431CB (`STM32G431CBUx`, `thumbv7em-none-eabihf`), with the other
board not running the same test and with the bench isolated at 250 kbit/s:

```sh
export DEFMT_LOG=info
KORRI_HIL_CAN=can0 KORRI_HIL_PROBE=<BOARD_A_PROBE_SELECTOR> KORRI_HIL_OUT=./hil-results/board-a just hil rx_commanded_address
KORRI_HIL_CAN=can0 KORRI_HIL_PROBE=<BOARD_B_PROBE_SELECTOR> KORRI_HIL_OUT=./hil-results/board-b just hil rx_commanded_address
```

Only this test firmware calls `with_commanded_address_rx()`. The host opens the injector
only after capture of its exact global 60928 claim from SA 90, DLC 8, NAME
`0x409691011CBAB3A1`. It then sends only the scenario's fixed BAM byte fixtures from SA 91
and the two fixed competing claims; it does not derive a target from the bus. The DUT's
configured candidates are `[90, 94]`:

1. Command 92 and require an actual claim, then a confirmed acquisition event from the
   Embassy runner. Send command 93 during the claim for 92. The DUT must receive the exact
   frames while still `Claiming(92)`, confirm 92 at the original 250 ms deadline (DUT check:
   248–260 ms from receipt of the first command's final TP.DT), and hold it with no replay.
2. Command 94 and defeat its pending claim with a lower test NAME. The DUT must go back to
   90, the start of its configured strategy, and acquire it without notifying the application.
   Defeat 90 with a second lower test NAME: the strategy must skip the lost 94 and enter
   `CannotClaim` (claim from SA 254), still without notification.
3. Command 95 while the DUT is in `CannotClaim`, before its normal retry. Require a claim and
   confirmed acquisition event for 95, then a stable hold without any further event.

The host oracle checks the ordered wire transcript (claims, both competitors, BAM IDs,
DLCs and all bytes). The firmware separately checks reception, published engine states,
confirmation timestamps and events, with a 20 s deadline and 300 ms no-event/no-replay
checks after each commanded acquisition. After the initial claim, the host allows 1 s for
any claim that gates the next injection; a collision or ignored command arriving outside
arbitration fails the DUT verdict. Both verdicts must pass. This checks these RX behaviors
on this bench; it is not normative certification or a general ISO TP sender.

The firmware ends with a semihosting call that faults when no debugger is attached: flashed
boards are test images, to be reflashed with their normal firmware afterwards.

`hil/firmware` and `hil/host` are independent cargo projects (no workspace, not part of the
published crate). `just ci` runs fmt and clippy on both, plus `cargo test --locked` on the host,
without accessing the bench.

A forced kill after the timeout's 5 s grace can be reported as "firmware killed by a signal"
rather than "timeout"; both fail the verdict. Cleanup after interrupting or killing the host
itself (Ctrl-C/SIGKILL) has not been validated.
