//! Claim without a runtime: [`AddressClaimEngine`] is synchronous and does no
//! I/O. It takes a millisecond reading and an optional frame, and returns a
//! [`ClaimOutput`]. A bare-metal main loop drives it with no executor or timer.
//!
//! ```rust,ignore
//! loop {
//!     let received = bus.try_recv(now_ms);
//!     let mut output = engine.poll(now_ms, received.as_ref());
//!
//!     // Emit first: a request on the exact ms the window closes yields a
//!     // defence frame *and* `Claimed`. Returning on status would drop it.
//!     if let Some(frame) = output.tx {
//!         bus.send(&frame);
//!         output = engine.tx_sent(now_ms); // starts the timer
//!     }
//!     if let ClaimStatus::Claimed(address) = output.status {
//!         return address;
//!     }
//!     // `wake_at_ms` is an upper bound, not a sleep order; `None` is not "done".
//!     now_ms += match output.wake_at_ms {
//!         Some(d) => d.saturating_sub(now_ms).clamp(1, TICK_MS),
//!         None => TICK_MS,
//!     };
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
    /// Emitting for the carried address and waiting out the arbitration window.
    /// The address is not usable yet.
    Claiming(u8),
    /// The carried address is held and may be emitted from.
    Claimed(u8),
    /// Every candidate address was refused. A retry is pending.
    CannotClaim,
    /// A pending claim met an external claim with the same NAME.
    /// No address is usable and the engine is silent until recreated.
    NameConflict,
}

impl ClaimStatus {
    /// The address the node may emit from, `None` in every other state.
    ///
    /// `Claiming` returns `None` on purpose. The arbitration window is still
    /// open, so the address is not ours yet.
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
    Claiming { frame: CanFrame, deadline_ms: u64 },
    Claimed { frame: CanFrame },
    CannotClaim { retry_at_ms: u64 },
    NameConflict,
}

pub struct AddressClaimEngine<'a> {
    my_name: IsoName,
    addr_iterator: AddressClaimIterator<'a>,
    strategy: AddressClaimStrategy<'a>,
    // A commanded candidate is tried separately and skipped by the fallback iterator.
    commanded_address: Option<u8>,
    state: State,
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
            State::Claiming { frame, deadline_ms } => {
                let wake_at_ms = (!self.tx_pending).then_some(deadline_ms);
                (ClaimStatus::Claiming(frame.id.source_address()), wake_at_ms)
            }
            State::Claimed { frame } => (ClaimStatus::Claimed(frame.id.source_address()), None),
            State::CannotClaim { retry_at_ms } => {
                let wake_at_ms = (!self.tx_pending).then_some(retry_at_ms);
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

    fn start_claim(&mut self) -> ClaimOutput {
        self.addr_iterator = AddressClaimIterator::new(self.strategy);
        self.commanded_address = None;
        self.claim_next_candidate()
    }

    fn claim_next_candidate(&mut self) -> ClaimOutput {
        let mut address = self.addr_iterator.try_next_addr();
        while self.commanded_address == Some(address) {
            address = self.addr_iterator.try_next_addr();
        }
        self.claim(address)
    }

    fn claim(&mut self, address: u8) -> ClaimOutput {
        let frame = build_address_claim_frame(self.my_name, address);
        // No deadline is exposed or used until tx_sent acknowledges the frame.
        self.state = if address == NULL_ADDR_254 {
            State::CannotClaim { retry_at_ms: 0 }
        } else {
            State::Claiming {
                frame,
                deadline_ms: 0,
            }
        };
        self.tx_pending = true;
        self.output(Some(frame))
    }

    #[cfg(any(test, feature = "embassy", feature = "tokio"))]
    pub(in crate::protocol::management) fn name(&self) -> IsoName {
        self.my_name
    }

    /// Offer a complete, validated Commanded Address for this engine's NAME.
    /// The caller opts in explicitly by calling this method; `poll` alone does
    /// not decode commands. A rejected command is only a clock tick.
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
        self.claim(address)
    }

    /// Poll with a frame known to have been emitted by this Controller Application.
    /// Its own claim is ignored, but its own global Request still gets a response.
    /// Use `poll` for bus traffic and for frames from sibling applications.
    pub fn poll_local(&mut self, now_ms: u64, frame: &CanFrame) -> ClaimOutput {
        self.poll_with_loopback(now_ms, Some(frame), true, core::iter::empty())
    }

    /// Acknowledge a successful send, starting any timer that depends on it.
    /// Call after emitting each `ClaimOutput::tx`.
    pub fn tx_sent(&mut self, now_ms: u64) -> ClaimOutput {
        if self.tx_pending {
            match &mut self.state {
                State::Claiming { deadline_ms, .. } => {
                    *deadline_ms = now_ms.saturating_add(CLAIM_DELAY_MS as u64);
                }
                State::CannotClaim { retry_at_ms } => {
                    *retry_at_ms = now_ms.saturating_add(CANNOT_CLAIM_RETRY_DELAY_MS as u64);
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
        rx: Option<&CanFrame>,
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

        // TODO!: check the pseudo-random delay for claiming
        match self.state {
            // Not started. Whatever arrived, the campaign begins now.
            //
            // A request is not special-cased here. Answering it with a Cannot
            // Claim and staying put would leave the node addressless for as long
            // as requests keep coming: the runner reads the bus before the wake
            // deadline, so a steady stream always wins the race. The Address
            // Claim `start_claim` emits is itself the answer to the request, and
            // a strategy with no claimable address emits the Cannot Claim anyway.
            State::Unclaimed => self.start_claim(),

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
                            ClaimRelation::WeLose => return self.claim_next_candidate(),
                            ClaimRelation::SameName => {
                                self.state = State::NameConflict;
                                return ClaimOutput {
                                    event: Some(ClaimEvent::NameConflict),
                                    ..self.output(None)
                                };
                            }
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
                        return self.claim_next_candidate();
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
                            ClaimRelation::WeLose => return self.claim_next_candidate(),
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

            State::CannotClaim { retry_at_ms } => {
                // The retry comes first: answering requests must not postpone it.
                if now_ms >= retry_at_ms {
                    return self.start_claim();
                }

                let tx = match rx {
                    Some(recv_frame)
                        if is_addressed_claim_request_message(recv_frame, NULL_ADDR_254) =>
                    {
                        Some(build_address_claim_frame(self.my_name, NULL_ADDR_254))
                    }
                    _ => None,
                };

                self.output(tx)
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
