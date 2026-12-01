//! Claim without a runtime: [`AddressClaimEngine`] is synchronous and does no
//! I/O. It takes a millisecond reading and an optional frame, and returns a
//! [`ClaimOutput`]. A bare-metal main loop drives it without an executor.
//! The first claim and each Cannot Claim use a NAME-seeded delay of
//! 0.6 ms times a pseudo-random byte, rounded up to whole milliseconds.
//! Keep polling for incoming frames during the delay. A same-NAME claim
//! can stop the first attempt before the engine returns it for sending. Other
//! NAMEs take part in arbitration once the send is acknowledged. The first
//! claim also answers any claim requests received during its wait. Defences and
//! ordinary reclaims (including retries) do not wait.
//!
//! [`AddressClaimEngine::tx_sent`] starts the 250 ms arbitration window or,
//! after the initial Cannot Claim, the 10 s retry window. In Cannot Claim,
//! requests share any already scheduled send. Subsequent replies do not move
//! the retry deadline, and a due retry takes precedence over a delayed reply.
//!
//! ```rust,ignore
//! loop {
//!     let received = bus.try_recv();
//!     let mut output = engine.poll(clock.now_ms(), received.as_ref());
//!
//!     // Emit first: a request on the exact ms the window closes yields a
//!     // defence frame *and* `Claimed`. Returning on status would drop it.
//!     if let Some(frame) = output.tx {
//!         bus.send(&frame)?;
//!         output = engine.tx_sent(clock.now_ms());
//!     }
//!     if let ClaimStatus::Claimed(address) = output.status {
//!         return Ok(address);
//!     }
//!     // `wake_at_ms` is an upper bound, not a sleep order; `None` is not "done".
//!     let wait_ms = match output.wake_at_ms {
//!         Some(d) => d.saturating_sub(clock.now_ms()).min(TICK_MS),
//!         None => TICK_MS,
//!     };
//!     wait_for_rx_or_timeout(wait_ms);
//! }
//! ```
//!
//! The library ships no blocking facade: no trait covers `try_recv`, an
//! interrupt flag, a FIFO and a scheduler tick honestly.
//!
//! Example: `cargo run --example blocking_claim --features std`.

use crate::{
    error::ClaimFault::{self},
    protocol::{
        constants::{
            addr_mgmt_pgns::{CLAIM_PGN_60928, REQUEST_PGN_59904, REQUEST_PGN_LEN},
            address::{self, GLOBAL, NULL_ADDR_254},
            iso_delay::{CANNOT_CLAIM_RETRY_DELAY_MS, CLAIM_DELAY_MS},
        },
        management::{
            address_claiming::{
                build_address_claim_frame, classify_claim, AddressClaimIterator,
                AddressClaimStrategy, ClaimRelation,
            },
            iso_name::IsoName,
        },
        transport::can_frame::CanFrame,
    },
};

/// What one engine step decided: an emission, a status, a deadline, and an event.
///
/// An emission or event can happen without a change of state, and a state
/// change does not imply a deadline.
///
/// # Contract
///
/// * `tx` carries at most one frame to emit.
/// * Handle `event` from this step; [`AddressClaimEngine::tx_sent`] does not
///   repeat it when acknowledging a successful emission.
/// * `status` is the state **after** `rx` and the deadlines have been handled.
/// * `wake_at_ms` is an **absolute** deadline. It lives in the same domain as
///   the `now_ms` passed to [`AddressClaimEngine::poll`].
/// * `wake_at_ms: None` means no timer is pending. It never means the engine is
///   done. An incoming frame must still wake it.
/// * **If `tx` is present, emit it before leaving the loop on `status`.** A
///   `Claimed` handed back with a defence frame still owes that frame to the
///   bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimOutput {
    /// The frame to emit, if any.
    pub tx: Option<CanFrame>,
    /// The state the engine is in now.
    pub status: ClaimStatus,
    /// Absolute deadline at which `poll` must be called again, if any.
    pub wake_at_ms: Option<u64>,
    /// A one-shot notification from this step, independent of `status` and `tx`.
    pub event: Option<ClaimEvent>,
}

/// An address-management notification. It is not a new claim status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimEvent {
    /// An external Address Claim carries this Controller Application's NAME.
    /// While held, each such claim is reported, even if a defence is rate
    /// limited. A pending attempt reports it once and stops in `NameConflict`.
    NameConflict,
    /// This Controller Application acquired the commanded address after arbitration.
    /// The application may persist it. Never emitted for receipt, loss or fallback.
    CommandedAddressAcquired(u8),
}

/// The engine's state as the caller sees it.
///
/// There is no `Unclaimed` variant. The first `poll` always starts a campaign,
/// so the engine is never observed before one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    /// Preparing to emit for the carried address, or waiting out arbitration.
    /// The address is not usable yet.
    Claiming(u8),
    /// The carried address is held and may be emitted from.
    Claimed(u8),
    /// No candidate address remains. Cannot Claim may still be waiting to go
    /// out; the retry timer starts when that send is acknowledged.
    CannotClaim,
    /// A pending claim met an external claim with the same NAME.
    /// No address is usable and the engine is silent until recreated.
    NameConflict,
}

impl ClaimStatus {
    /// The address the node may emit from, `None` in every other state.
    ///
    /// `Claiming` returns `None` on purpose. Arbitration has not finished, so
    /// the address is not ours yet.
    pub fn claimed_address(&self) -> Option<u8> {
        match self {
            Self::Claimed(address) => Some(*address),
            _ => None,
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
enum State {
    Unclaimed,
    WaitingFirst {
        frame: CanFrame,
        send_at_ms: u64,
    },
    Claiming {
        frame: CanFrame,
        deadline_ms: u64,
    },
    Claimed {
        frame: CanFrame,
    },
    CannotClaim {
        send_at_ms: Option<u64>,
        retry_at_ms: Option<u64>,
    },
    NameConflict,
}

pub struct AddressClaimEngine<'a> {
    my_name: IsoName,
    addr_iterator: AddressClaimIterator<'a>,
    strategy: AddressClaimStrategy<'a>,
    // A commanded candidate is tried separately and skipped by the fallback iterator.
    commanded_address: Option<u8>,
    state: State,
    random_state: u64,
    tx_pending: bool,
    last_name_defence_ms: Option<u64>,
}

impl<'a> AddressClaimEngine<'a> {
    pub fn new(my_name: IsoName, strategy: AddressClaimStrategy<'a>) -> Result<Self, ClaimFault> {
        if !IsoName::is_addr_capable_and_isoname_match(&my_name, strategy) {
            return Err(ClaimFault::InconsistentStrategy);
        }
        Ok(Self {
            my_name,
            addr_iterator: AddressClaimIterator::new(strategy),
            strategy,
            commanded_address: None,
            state: State::Unclaimed,
            random_state: my_name.raw(),
            tx_pending: false,
            last_name_defence_ms: None,
        })
    }

    /// Derive status and deadline from state, never from call-site decisions.
    fn output(&self, tx: Option<CanFrame>) -> ClaimOutput {
        let (status, wake_at_ms) = match self.state {
            // Unreachable: `output` only runs after a transition, and every
            // transition leaves `Unclaimed` behind for good.
            State::Unclaimed => unreachable!("output() called before the first campaign"),
            State::WaitingFirst { frame, send_at_ms } => (
                ClaimStatus::Claiming(frame.id.source_address()),
                Some(send_at_ms),
            ),
            State::Claiming { frame, deadline_ms } => {
                let wake_at_ms = (!self.tx_pending).then_some(deadline_ms);
                (ClaimStatus::Claiming(frame.id.source_address()), wake_at_ms)
            }
            State::Claimed { frame } => (ClaimStatus::Claimed(frame.id.source_address()), None),
            State::CannotClaim {
                send_at_ms,
                retry_at_ms,
            } => {
                let wake_at_ms = match (send_at_ms, retry_at_ms) {
                    (Some(send), Some(retry)) => Some(send.min(retry)),
                    (send, retry) => send.or(retry),
                };
                (ClaimStatus::CannotClaim, wake_at_ms)
            }
            State::NameConflict => (ClaimStatus::NameConflict, None),
        };

        ClaimOutput {
            tx,
            status,
            wake_at_ms,
            event: None,
        }
    }

    fn delayed_send_at(&mut self, now_ms: u64) -> u64 {
        // SplitMix64 mixes the whole NAME, including consecutive unique numbers.
        self.random_state = self.random_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.random_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let byte = ((z ^ (z >> 31)) >> 56) as u8;
        now_ms.saturating_add((u64::from(byte) * 3).div_ceil(5))
    }

    fn reset_strategy(&mut self) {
        self.addr_iterator = AddressClaimIterator::new(self.strategy);
        self.commanded_address = None;
    }

    fn claim_next_candidate(&mut self, now_ms: u64) -> ClaimOutput {
        let mut address = self.addr_iterator.try_next_addr();
        while self.commanded_address == Some(address) {
            address = self.addr_iterator.try_next_addr();
        }
        if address == NULL_ADDR_254 {
            self.schedule_cannot_claim(now_ms, None)
        } else {
            self.send_claim(build_address_claim_frame(self.my_name, address))
        }
    }

    fn send_claim(&mut self, frame: CanFrame) -> ClaimOutput {
        // No arbitration deadline is exposed until tx_sent acknowledges the frame.
        self.state = State::Claiming {
            frame,
            deadline_ms: 0,
        };
        self.tx_pending = true;
        self.output(Some(frame))
    }

    fn schedule_cannot_claim(&mut self, now_ms: u64, retry_at_ms: Option<u64>) -> ClaimOutput {
        let send_at_ms = self.delayed_send_at(now_ms);
        if send_at_ms == now_ms {
            self.send_cannot_claim(retry_at_ms)
        } else {
            self.state = State::CannotClaim {
                send_at_ms: Some(send_at_ms),
                retry_at_ms,
            };
            self.output(None)
        }
    }

    fn send_cannot_claim(&mut self, retry_at_ms: Option<u64>) -> ClaimOutput {
        self.state = State::CannotClaim {
            send_at_ms: None,
            retry_at_ms,
        };
        self.tx_pending = true;
        self.output(Some(build_address_claim_frame(self.my_name, NULL_ADDR_254)))
    }

    fn name_conflict(&mut self) -> ClaimOutput {
        self.state = State::NameConflict;
        ClaimOutput {
            event: Some(ClaimEvent::NameConflict),
            ..self.output(None)
        }
    }

    #[cfg(any(test, feature = "embassy", feature = "tokio"))]
    pub(in crate::protocol::management) fn name(&self) -> IsoName {
        self.my_name
    }

    /// Offer a complete, validated Commanded Address for this engine's NAME.
    /// The caller opts in explicitly by calling this method; `poll` alone does
    /// not decode commands. A valid command accepted in `CannotClaim` replaces
    /// any delayed Cannot Claim that has not been returned in `ClaimOutput::tx`.
    /// A rejected command is only a clock tick.
    pub fn commanded(&mut self, now_ms: u64, address: u8) -> ClaimOutput {
        let can_start = match self.state {
            State::Claimed { frame } => address != frame.id.source_address(),
            State::CannotClaim { .. } => true,
            _ => false,
        };
        if self.tx_pending || !can_start || !address::is_claimable(address) {
            return self.poll(now_ms, None);
        }

        // The configured strategy is the fallback, not modified by the command.
        self.addr_iterator = AddressClaimIterator::new(self.strategy);
        self.commanded_address = Some(address);
        self.send_claim(build_address_claim_frame(self.my_name, address))
    }

    /// Poll with a frame known to have been emitted by this Controller Application.
    /// Its own claim is ignored, but its own global Request still gets a response.
    /// Use `poll` for bus traffic and for frames from sibling applications.
    pub fn poll_local(&mut self, now_ms: u64, frame: &CanFrame) -> ClaimOutput {
        self.poll_with_loopback(now_ms, Some(frame), true, core::iter::empty())
    }

    /// Acknowledge a successful send, starting any timer that depends on it.
    /// After each successful send of `ClaimOutput::tx`, pass a fresh clock reading.
    /// The address manager calls this after `CanBus::send` succeeds, which may
    /// mean acceptance into a driver queue rather than physical transmission.
    pub fn tx_sent(&mut self, now_ms: u64) -> ClaimOutput {
        if self.tx_pending {
            match &mut self.state {
                State::Claiming { deadline_ms, .. } => {
                    *deadline_ms = now_ms.saturating_add(CLAIM_DELAY_MS as u64);
                }
                State::CannotClaim { retry_at_ms, .. } => {
                    retry_at_ms.get_or_insert_with(|| {
                        now_ms.saturating_add(u64::from(CANNOT_CLAIM_RETRY_DELAY_MS))
                    });
                }
                State::Claimed { .. } => self.last_name_defence_ms = Some(now_ms),
                _ => unreachable!("pending send without a frame"),
            }
            self.tx_pending = false;
        }

        self.output(None)
    }

    // Strategy:
    // 1. Try the preferred address first.
    // 2. If the equipment is Arbitrary Address Capable (AAC), walk upwards from
    //    the preferred address over the whole claimable range, wrapping around.
    // 3. After each attempt, listen for competing claims for 250 ms.
    // 4. Defend the address if the local NAME wins, otherwise move to the next one.
    /// Advance the engine with the clock and, optionally, a frame from the bus.
    pub fn poll(&mut self, now_ms: u64, rx: Option<&CanFrame>) -> ClaimOutput {
        self.poll_with_loopback(now_ms, rx, false, core::iter::empty())
    }

    /// Pending sibling claims have already gone out on the bus, but have not
    /// reached their turn in the runner's software loopback.
    pub(in crate::protocol::management) fn poll_with_loopback<'frame>(
        &mut self,
        now_ms: u64,
        rx: Option<&'frame CanFrame>,
        own_frame: bool,
        mut pending_sibling_claims: impl Iterator<Item = &'frame CanFrame>,
    ) -> ClaimOutput {
        let rx = rx.filter(|frame| !own_frame || frame.id.pgn() != CLAIM_PGN_60928);
        if self.tx_pending {
            let tx = match self.state {
                State::Claiming { frame, .. } | State::Claimed { frame } => frame,
                State::CannotClaim { .. } => build_address_claim_frame(self.my_name, NULL_ADDR_254),
                _ => unreachable!("pending send without a frame"),
            };
            return self.output(Some(tx));
        }

        if self.state == State::Unclaimed {
            let address = self.addr_iterator.try_next_addr();
            if address == NULL_ADDR_254 {
                return self.schedule_cannot_claim(now_ms, None);
            }
            self.state = State::WaitingFirst {
                frame: build_address_claim_frame(self.my_name, address),
                send_at_ms: self.delayed_send_at(now_ms),
            };
        }

        match self.state {
            State::Unclaimed => unreachable!("campaign has started"),
            State::WaitingFirst { frame, send_at_ms } => {
                let address = frame.id.source_address();
                if rx.into_iter().chain(pending_sibling_claims).any(|claim| {
                    matches!(
                        classify_claim(claim, self.my_name, address),
                        ClaimRelation::SameName
                    )
                }) {
                    return self.name_conflict();
                }
                // The first claim itself answers any requests during this wait.
                if now_ms >= send_at_ms {
                    self.send_claim(frame)
                } else {
                    self.output(None)
                }
            }

            State::Claiming { frame, deadline_ms } => {
                let mut tx = None;

                if let Some(recv_frame) = rx {
                    if is_addressed_claim_request_message(recv_frame, frame.id.source_address()) {
                        tx = Some(frame);
                    } else {
                        match classify_claim(recv_frame, self.my_name, frame.id.source_address()) {
                            // A loss outranks the deadline, including at the exact
                            // millisecond it expires: winning the wait does not
                            // make the address ours if someone better claimed it.
                            ClaimRelation::WeLose => return self.claim_next_candidate(now_ms),
                            ClaimRelation::SameName => return self.name_conflict(),
                            // We win: defend, deadline untouched.
                            ClaimRelation::WeWin => tx = Some(frame),
                            ClaimRelation::Unrelated | ClaimRelation::PeerCannotClaim => {}
                        }
                    }
                }

                // The deadline is consumed whatever the frame did, so a bus that
                // requests or loses arbitration on every poll cannot starve the
                // acquisition.
                if now_ms >= deadline_ms {
                    let address = frame.id.source_address();
                    // A queued winner already on the bus can rule out this address.
                    // Unrelated loopback traffic must not postpone the deadline.
                    if pending_sibling_claims.any(|claim| {
                        matches!(
                            classify_claim(claim, self.my_name, address),
                            ClaimRelation::WeLose
                        )
                    }) {
                        return self.claim_next_candidate(now_ms);
                    }
                    self.state = State::Claimed { frame };
                    if self.commanded_address == Some(address) {
                        return ClaimOutput {
                            event: Some(ClaimEvent::CommandedAddressAcquired(address)),
                            ..self.output(tx)
                        };
                    }
                }

                self.output(tx)
            }

            State::Claimed { frame } => {
                let mut tx = None;

                if let Some(recv_frame) = rx {
                    if is_addressed_claim_request_message(recv_frame, frame.id.source_address()) {
                        tx = Some(frame);
                    } else {
                        match classify_claim(recv_frame, self.my_name, frame.id.source_address()) {
                            ClaimRelation::WeLose => return self.claim_next_candidate(now_ms),
                            ClaimRelation::WeWin => tx = Some(frame),
                            ClaimRelation::SameName => {
                                self.tx_pending = self.last_name_defence_ms.is_none_or(|last| {
                                    now_ms.saturating_sub(last) >= u64::from(CLAIM_DELAY_MS)
                                });
                                return ClaimOutput {
                                    event: Some(ClaimEvent::NameConflict),
                                    ..self.output(self.tx_pending.then_some(frame))
                                };
                            }
                            ClaimRelation::Unrelated | ClaimRelation::PeerCannotClaim => {}
                        }
                    }
                }

                self.output(tx)
            }

            State::CannotClaim {
                send_at_ms,
                retry_at_ms,
            } => {
                // A retry supersedes any reply not yet handed to the driver.
                if retry_at_ms.is_some_and(|at| now_ms >= at) {
                    self.reset_strategy();
                    return self.claim_next_candidate(now_ms);
                }
                if let Some(send_at_ms) = send_at_ms {
                    // Requests coalesce without moving this deadline.
                    if now_ms >= send_at_ms {
                        return self.send_cannot_claim(retry_at_ms);
                    }
                } else if rx
                    .is_some_and(|frame| is_addressed_claim_request_message(frame, NULL_ADDR_254))
                {
                    return self.schedule_cannot_claim(now_ms, retry_at_ms);
                }
                self.output(None)
            }
            State::NameConflict => self.output(None),
        }
    }

    /// return an Option with Some(addr) if claimed address, otherwise None.
    pub fn claimed_address(&self) -> Option<u8> {
        match self.state {
            State::Claimed { frame } => Some(frame.id.source_address()),
            _ => None,
        }
    }
}

fn is_addressed_claim_request_message(frame: &CanFrame, curr_addr: u8) -> bool {
    if frame.id.pgn() != REQUEST_PGN_59904 || frame.len < REQUEST_PGN_LEN {
        return false;
    }
    // The requested PGN is 3 bytes; the padding bytes are not part of it.
    let requested_pgn = u32::from_le_bytes([frame.data[0], frame.data[1], frame.data[2], 0]);

    requested_pgn == CLAIM_PGN_60928
        && frame
            .id
            .destination()
            .is_some_and(|request_addr| request_addr == curr_addr || request_addr == GLOBAL)
}

#[cfg(test)]
pub mod tests;
