use crate::{
    error::ClaimFault,
    protocol::{
        constants::{addr_mgmt_pgns, address, iso_delay::REQUEST_DELAY_MS},
        management::{address_claiming::extract_name_from_claim, iso_name::IsoName},
        transport::{can_frame::CanFrame, can_id::CanId},
    },
};

#[derive(PartialEq, Eq)]
pub enum RequestAction {
    Send(CanFrame),
    Wait(u32),
    Done(usize),
}

/// The same NAME was seen at two addresses without an observed loss of the
/// previous address. This observation does not establish that there are two
/// devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameSeenAtTwoAddresses {
    pub name: IsoName,
    pub previous_address: u8,
    pub observed_address: u8,
}

#[derive(PartialEq, Eq)]
pub enum State {
    Idle,
    Sending(CanFrame),
    Listening {
        device_count: usize,
        deadline_ms: u64,
    },
}

/// Collect an address catalogue from the global claims received during one request.
/// [`RequestAction::Done`] gives the length of the valid prefix of the caller's
/// buffer. This is a bounded view of the observed claims, not proof of address
/// ownership.
pub struct AddressRequester<'a> {
    state: State,
    source_address: u8,
    discovered_devices: &'a mut [(u8, IsoName)],
}

impl<'a> AddressRequester<'a> {
    /// `source_address` must be an address the node actually holds, from
    /// `claimed_address()`. A request is an ordinary addressed message: 255 is
    /// the broadcast destination, never a valid source.
    pub fn new(source_address: u8, discovered_devices: &'a mut [(u8, IsoName)]) -> Self {
        Self {
            state: State::Idle,
            source_address,
            discovered_devices,
        }
    }

    /// Start the timer after the request was sent.
    pub fn tx_sent(&mut self, now_ms: u64) {
        if matches!(self.state, State::Sending(_)) {
            self.state = State::Listening {
                device_count: 0,
                deadline_ms: now_ms.saturating_add(REQUEST_DELAY_MS as u64),
            };
        }
    }

    /// Advance discovery without returning diagnostics.
    pub fn poll(
        &mut self,
        now_ms: u64,
        rx: Option<&CanFrame>,
    ) -> Result<RequestAction, ClaimFault> {
        self.poll_with_diagnostic(now_ms, rx)
            .map(|(action, _)| action)
    }

    /// Advance discovery and return the action and any diagnostic from this poll.
    /// A claim of a different address by a NAME still in the catalogue is
    /// reported even if the new claim loses arbitration. An unchanged claim or
    /// a NAME no longer in the catalogue does not trigger the diagnostic.
    pub fn poll_with_diagnostic(
        &mut self,
        now_ms: u64,
        rx: Option<&CanFrame>,
    ) -> Result<(RequestAction, Option<NameSeenAtTwoAddresses>), ClaimFault> {
        let output = match self.state {
            State::Idle => {
                if !address::is_claimable(self.source_address) {
                    return Err(ClaimFault::RequestAddressClaimErr);
                }

                let mut data = [0xFFu8; 8];
                let pgn_bytes = addr_mgmt_pgns::CLAIM_PGN_60928.to_le_bytes();
                data[0..3].copy_from_slice(&pgn_bytes[0..3]);

                let request_frame = CanFrame {
                    id: CanId::builder(addr_mgmt_pgns::REQUEST_PGN_59904, self.source_address)
                        .to_destination(address::GLOBAL)
                        .with_priority(6)
                        .build()
                        .map_err(|_| ClaimFault::RequestAddressClaimErr)?,
                    data,
                    len: 3,
                };

                self.state = State::Sending(request_frame);
                (RequestAction::Send(request_frame), None)
            }
            State::Sending(frame) => (RequestAction::Send(frame), None),
            State::Listening {
                mut device_count,
                deadline_ms,
            } => {
                let remaining_ms = deadline_ms.saturating_sub(now_ms);
                if remaining_ms == 0 {
                    self.state = State::Idle;
                    return Ok((RequestAction::Done(device_count), None));
                }

                let diagnostic =
                    rx.and_then(|frame| self.reconcile_claim(&mut device_count, frame));
                self.state = State::Listening {
                    device_count,
                    deadline_ms,
                };
                (RequestAction::Wait(remaining_ms as u32), diagnostic)
            }
        };
        Ok(output)
    }

    fn reconcile_claim(
        &mut self,
        device_count: &mut usize,
        frame: &CanFrame,
    ) -> Option<NameSeenAtTwoAddresses> {
        let name = extract_name_from_claim(frame).ok()?;
        let source = frame.id.source_address();
        let cannot_claim = source == address::NULL_ADDR_254;
        if !cannot_claim && !address::is_claimable(source) {
            return None;
        }

        let devices = &mut *self.discovered_devices;
        let active = &devices[..*device_count];
        let previous = active
            .iter()
            .position(|&(_, listed_name)| listed_name == name);
        let diagnostic = if cannot_claim {
            None
        } else {
            if previous.is_some_and(|index| active[index].0 == source) {
                return None;
            }
            let diagnostic = previous.map(|index| NameSeenAtTwoAddresses {
                name,
                previous_address: active[index].0,
                observed_address: source,
            });

            if let Some(incumbent) = active.iter().position(|&(addr, _)| addr == source) {
                if name < devices[incumbent].1 {
                    devices[incumbent] = (source, name);
                }
            } else {
                if let Some(index) = previous {
                    devices[index] = (source, name);
                } else if *device_count < devices.len() {
                    devices[*device_count] = (source, name);
                    *device_count += 1;
                }
                return diagnostic;
            }
            diagnostic
        };

        // The old entry is stale after Cannot Claim or a move to an occupied address, even on loss.
        if let Some(index) = previous {
            devices.copy_within(index + 1..*device_count, index);
            *device_count -= 1;
        }
        diagnostic
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::management::address_claiming::build_address_claim_frame;

    #[test]
    fn request_timer_starts_after_send() {
        let mut devices = [(0, IsoName::from_raw(0))];
        let mut requester = AddressRequester::new(17, &mut devices);
        let claim = build_address_claim_frame(IsoName::from_raw(1), 42);

        assert!(matches!(
            requester.poll(100, None),
            Ok(RequestAction::Send(_))
        ));
        assert!(matches!(
            requester.poll(500, Some(&claim)),
            Ok(RequestAction::Send(_))
        ));

        requester.tx_sent(500);
        assert!(matches!(
            requester.poll(799, None),
            Ok(RequestAction::Wait(1))
        ));
        assert!(matches!(
            requester.poll_with_diagnostic(800, Some(&claim)),
            Ok((RequestAction::Done(0), None))
        ));
    }

    #[test]
    fn invalid_source_addresses_are_rejected() {
        for source_address in 252..=255 {
            let mut devices = [];
            let mut requester = AddressRequester::new(source_address, &mut devices);

            assert!(matches!(
                requester.poll(0, None),
                Err(ClaimFault::RequestAddressClaimErr)
            ));
        }
    }

    #[test]
    fn only_global_claims_with_eight_bytes_are_listed() {
        let source = 42;
        let name = IsoName::from_raw(1);
        let empty_slot = (0, IsoName::from_raw(0));
        for (destination, len, expected_count, expected_device) in [
            (address::GLOBAL, 8, 1, (source, name)),
            (address::GLOBAL, 7, 0, empty_slot),
            (address::GLOBAL, 9, 0, empty_slot),
            (7, 8, 0, empty_slot),
        ] {
            let mut devices = [empty_slot];
            let mut requester = AddressRequester::new(17, &mut devices);
            assert!(matches!(
                requester.poll(0, None),
                Ok(RequestAction::Send(_))
            ));
            requester.tx_sent(0);

            let claim = CanFrame {
                id: CanId::builder(addr_mgmt_pgns::CLAIM_PGN_60928, source)
                    .to_destination(destination)
                    .with_priority(6)
                    .build()
                    .unwrap(),
                data: name.raw().to_le_bytes(),
                len,
            };
            assert!(matches!(
                requester.poll(1, Some(&claim)),
                Ok(RequestAction::Wait(_))
            ));
            let Ok(RequestAction::Done(count)) = requester.poll(REQUEST_DELAY_MS as u64, None)
            else {
                panic!("discovery did not finish");
            };
            assert_eq!(count, expected_count, "destination {destination}");
            assert_eq!(devices[0], expected_device);
        }
    }

    #[test]
    fn claims_from_unclaimable_addresses_are_not_listed() {
        let mut devices = [(0u8, IsoName::from_raw(0)); 4];
        let mut requester = AddressRequester::new(17, &mut devices);
        assert!(matches!(
            requester.poll(0, None),
            Ok(RequestAction::Send(_))
        ));
        requester.tx_sent(0);

        // 254 is a node in Cannot Claim, 255 is never a valid source.
        for source in [252, 253, 254, 255, 0, 251] {
            let claim =
                build_address_claim_frame(IsoName::from_raw(0xAB00 + source as u64), source);
            assert!(matches!(
                requester.poll(10, Some(&claim)),
                Ok(RequestAction::Wait(_))
            ));
        }
        assert!(matches!(
            requester.poll(10_000, None),
            Ok(RequestAction::Done(2))
        ));
        assert_eq!(
            devices[..2],
            [
                (0, IsoName::from_raw(0xAB00)),
                (251, IsoName::from_raw(0xAB00 + 251))
            ]
        );
    }
}
