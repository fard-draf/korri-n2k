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

#[derive(PartialEq, Eq)]
pub enum State {
    Idle,
    Sending(CanFrame),
    Listening {
        device_count: usize,
        deadline_ms: u64,
    },
}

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

    pub fn poll(
        &mut self,
        now_ms: u64,
        rx: Option<&CanFrame>,
    ) -> Result<RequestAction, ClaimFault> {
        match self.state {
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
                Ok(RequestAction::Send(request_frame))
            }
            State::Sending(frame) => Ok(RequestAction::Send(frame)),
            State::Listening {
                mut device_count,
                deadline_ms,
            } => {
                let remaining_ms = deadline_ms.saturating_sub(now_ms);
                if remaining_ms == 0 {
                    self.state = State::Idle;
                    return Ok(RequestAction::Done(device_count));
                }

                let Some(frame) = rx else {
                    return Ok(RequestAction::Wait(remaining_ms as u32));
                };

                let Ok(name) = extract_name_from_claim(frame) else {
                    return Ok(RequestAction::Wait(remaining_ms as u32));
                };
                let address = frame.id.source_address();
                if !address::is_claimable(address) {
                    return Ok(RequestAction::Wait(remaining_ms as u32));
                }
                if device_count < self.discovered_devices.len() {
                    if !self.discovered_devices[0..device_count]
                        .iter()
                        .any(|(a, _)| *a == address)
                    {
                        self.discovered_devices[device_count] = (address, name);
                        device_count += 1;
                    }
                    self.state = State::Listening {
                        device_count,
                        deadline_ms,
                    };
                    return Ok(RequestAction::Wait(remaining_ms as u32));
                }
                // TODO!: add defmt warn -> if the buffer is full or empty, frame is ignored.
                Ok(RequestAction::Wait(remaining_ms as u32))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_timer_starts_after_send() {
        let mut devices = [];
        let mut requester = AddressRequester::new(17, &mut devices);

        assert!(matches!(
            requester.poll(100, None),
            Ok(RequestAction::Send(_))
        ));
        assert!(matches!(
            requester.poll(500, None),
            Ok(RequestAction::Send(_))
        ));

        requester.tx_sent(500);
        assert!(matches!(
            requester.poll(799, None),
            Ok(RequestAction::Wait(1))
        ));
        assert!(matches!(
            requester.poll(800, None),
            Ok(RequestAction::Done(0))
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
    fn non_global_claim_is_not_listed() {
        let source = 42;
        let name = IsoName::from_raw(1);
        let empty_slot = (0, IsoName::from_raw(0));
        for (destination, expected_count, expected_device) in
            [(address::GLOBAL, 1, (source, name)), (7, 0, empty_slot)]
        {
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
                len: 8,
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
        use crate::protocol::management::address_claiming::build_address_claim_frame;

        let mut devices = [(0u8, IsoName::from_raw(0)); 4];
        let mut requester = AddressRequester::new(17, &mut devices);
        assert!(matches!(
            requester.poll(0, None),
            Ok(RequestAction::Send(_))
        ));
        requester.tx_sent(0);

        // 254 is a node in Cannot Claim, 255 is never a valid source.
        for source in [254, 255, 42] {
            let claim =
                build_address_claim_frame(IsoName::from_raw(0xAB00 + source as u64), source);
            assert!(matches!(
                requester.poll(10, Some(&claim)),
                Ok(RequestAction::Wait(_))
            ));
        }
        assert!(matches!(
            requester.poll(10_000, None),
            Ok(RequestAction::Done(1))
        ));
        assert_eq!(devices[0], (42, IsoName::from_raw(0xAB00 + 42)));
    }
}
