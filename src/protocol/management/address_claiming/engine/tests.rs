use crate::protocol::{
    constants::{
        addr_mgmt_pgns::COMMAND_ADDR_65240,
        address::{CLAIMABLE_COUNT, GLOBAL},
    },
    transport::can_id::CanIdBuilder,
};

use super::*;

const ADDR_1: u8 = 1;
const ADDR_2: u8 = 2;
const ADDR_3: u8 = 144;
const ADDR_4: u8 = 244;
const STARTING_TIME: u64 = 123456789;
const MAX_RANDOM_DELAY_MS: u64 = 153;

// Acknowledge the first claim at a fixed instant for tests of later transitions.
fn first_tx_at(engine: &mut AddressClaimEngine, at: u64, rx: Option<&CanFrame>) -> ClaimOutput {
    let first = engine.poll(at - MAX_RANDOM_DELAY_MS, rx);
    if first.tx.is_some() {
        first
    } else {
        engine.poll(at, None)
    }
}

//==================================================================================OUTPUT_HELPERS
// Local, deliberately not a public builder: a test spells out all three axes so
// the derivation the engine performs in `output()` is asserted, not assumed.

/// A claim campaign step: a frame goes out and the arbitration window is open.
fn claiming(tx: CanFrame, address: u8, deadline_ms: u64) -> ClaimOutput {
    ClaimOutput {
        tx: Some(tx),
        status: ClaimStatus::Claiming(address),
        wake_at_ms: Some(deadline_ms),
        event: None,
    }
}

/// Waiting out the arbitration window with nothing to emit.
fn waiting_claim(address: u8, deadline_ms: u64) -> ClaimOutput {
    ClaimOutput {
        tx: None,
        status: ClaimStatus::Claiming(address),
        wake_at_ms: Some(deadline_ms),
        event: None,
    }
}

/// The address is held and the bus is quiet.
fn claimed(address: u8) -> ClaimOutput {
    ClaimOutput {
        tx: None,
        status: ClaimStatus::Claimed(address),
        wake_at_ms: None,
        event: None,
    }
}

/// The address is held and a frame is owed to the bus in the same step.
fn defending(tx: CanFrame, address: u8) -> ClaimOutput {
    ClaimOutput {
        tx: Some(tx),
        status: ClaimStatus::Claimed(address),
        wake_at_ms: None,
        event: None,
    }
}

/// No address left; the deadline is for a delayed send or a retry.
fn cannot_claim(tx: Option<CanFrame>, wake_at_ms: u64) -> ClaimOutput {
    ClaimOutput {
        tx,
        status: ClaimStatus::CannotClaim,
        wake_at_ms: Some(wake_at_ms),
        event: None,
    }
}

struct TestEngine<'a>(AddressClaimEngine<'a>);

impl TestEngine<'_> {
    fn start_at(&mut self, now_ms: u64, rx: Option<&CanFrame>) -> ClaimOutput {
        let output = first_tx_at(&mut self.0, now_ms, rx);
        assert!(output.tx.is_some(), "campaign must issue its first TX");
        self.ack(now_ms, output)
    }

    fn poll(&mut self, now_ms: u64, rx: Option<&CanFrame>) -> ClaimOutput {
        let output = self.0.poll(now_ms, rx);
        self.ack(now_ms, output)
    }

    fn ack(&mut self, now_ms: u64, output: ClaimOutput) -> ClaimOutput {
        if output.tx.is_none() {
            return output;
        }
        let sent = self.0.tx_sent(now_ms);
        ClaimOutput {
            tx: output.tx,
            event: output.event,
            ..sent
        }
    }
}

impl<'a> core::ops::Deref for TestEngine<'a> {
    type Target = AddressClaimEngine<'a>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for TestEngine<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

//==================================================================================FIXTURES

struct ClockTest {
    ms: u64,
}

impl ClockTest {
    fn new(start_value: u64) -> Self {
        Self { ms: start_value }
    }

    fn tick(&mut self, d: u64) -> u64 {
        self.ms += d;
        self.ms
    }
}

#[derive(Clone, Copy)]
struct Name(IsoName);

impl Default for Name {
    fn default() -> Self {
        Self(IsoName::from_raw(0x1234567890ABCDEF))
    }
}

impl Name {
    fn from_raw(raw: u64) -> Self {
        Self(IsoName::from_raw(raw))
    }
}

impl Name {
    fn new(strategy: AddressClaimStrategy) -> Self {
        let name = Name::default();
        match strategy {
            AddressClaimStrategy::Fixed { preferred: _ } => name,
            AddressClaimStrategy::SelfConfigurable { addresses: _ } => name,
            AddressClaimStrategy::Arbitrary { preferred: _ } => {
                let r_name = name.0.raw() | 1u64 << 63;
                assert_eq!(r_name, 0x9234567890ABCDEF);
                Name::from_raw(r_name)
            }
        }
    }

    fn conflict_priority_builder(mut self, name_priority: ConflictPriority) -> Self {
        match name_priority {
            ConflictPriority::BuiltToWin => self.0 = IsoName::from_raw(self.0.raw() & !0xFFFF),
            ConflictPriority::Normal => {}
            ConflictPriority::BuiltToLose => self.0 = IsoName::from_raw(self.0.raw() | 0xFFFF),
        }
        self
    }
}

/// Builds an ISO Request frame, `len` and `requested_pgn` left open to forge invalid ones.
fn build_request_frame(destination: u8, requested_pgn: u32, len: usize) -> CanFrame {
    let mut data = [0xFFu8; 8];
    data[0..REQUEST_PGN_LEN].copy_from_slice(&requested_pgn.to_le_bytes()[0..REQUEST_PGN_LEN]);

    CanFrame {
        id: CanIdBuilder::new(REQUEST_PGN_59904, ADDR_4)
            .to_destination(destination)
            .with_priority(6)
            .build()
            .expect("must be valid"),
        data,
        len,
    }
}

struct Instance<'a> {
    name: Name,
    preferred_addr: u8,
    can_frame_origin: CanFrame,
    can_frame_next: Option<CanFrame>,
    claimer: TestEngine<'a>,
}

enum CanFrameClass {
    Claiming,
    Normal,
}

enum ConflictPriority {
    BuiltToWin,
    Normal,
    BuiltToLose,
}

impl<'a> Instance<'a> {
    fn new(
        strategy: AddressClaimStrategy<'a>,
        can_frame_class: CanFrameClass,
        conflict_design: ConflictPriority,
    ) -> Self {
        let name = Name::new(strategy).conflict_priority_builder(conflict_design);
        let preferred_addr: u8 = match strategy {
            AddressClaimStrategy::Fixed { preferred } => preferred,
            AddressClaimStrategy::SelfConfigurable { addresses } => addresses[0],
            AddressClaimStrategy::Arbitrary { preferred } => preferred,
        };

        let can_frame: CanFrame = match can_frame_class {
            CanFrameClass::Claiming => build_address_claim_frame(name.0, preferred_addr),
            CanFrameClass::Normal => {
                let id = CanIdBuilder::new(129044, preferred_addr)
                    .build()
                    .expect("must be valid");
                CanFrame {
                    id,
                    data: [1u8; 8],
                    len: 8,
                }
            }
        };

        let claimer = TestEngine(
            AddressClaimEngine::new(name.0, strategy)
                .expect("Instance::new() // Claimer must be valid"),
        );

        Self {
            name,
            preferred_addr,
            can_frame_origin: can_frame,
            can_frame_next: None,
            claimer,
        }
    }
}

//==================================================================================CAMPAIGN

#[test]
fn test_addr_claim_machine_aac_without_rx() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);

    assert_eq!(my_inst.claimer.state, State::Unclaimed);

    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    timer.tick(10);

    assert_eq!(
        my_inst.claimer.poll(timer.ms, None),
        waiting_claim(my_preferred, deadline_ms)
    );

    timer.tick(240);

    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));
}

#[test]
fn test_claim_timer_starts_after_send() {
    let strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_1 };
    let mut instance = Instance::new(strategy, CanFrameClass::Claiming, ConflictPriority::Normal);
    let mut timer = ClockTest::new(STARTING_TIME);

    let output = instance.claimer.0.poll(timer.ms, None);
    assert_eq!(output.tx, None);
    let send_at = output.wake_at_ms.expect("first claim has a send deadline");
    assert!((1..=153).contains(&(send_at - timer.ms)));
    assert_eq!(
        instance.claimer.0.poll(send_at - 1, None),
        waiting_claim(ADDR_1, send_at)
    );
    timer.ms = send_at;
    assert_eq!(
        instance.claimer.0.poll(timer.ms, None),
        ClaimOutput {
            tx: Some(instance.can_frame_origin),
            wake_at_ms: None,
            ..waiting_claim(ADDR_1, send_at)
        }
    );

    timer.tick(300);
    let output = instance.claimer.0.poll(timer.ms, None);
    assert_eq!(output.wake_at_ms, None);
    assert!(output.tx.is_some());

    let deadline_ms = timer.ms + CLAIM_DELAY_MS as u64;
    assert_eq!(
        instance.claimer.tx_sent(timer.ms),
        waiting_claim(ADDR_1, deadline_ms)
    );

    assert_eq!(
        instance.claimer.0.poll(deadline_ms - 1, None),
        waiting_claim(ADDR_1, deadline_ms)
    );
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(instance.claimer.0.poll(timer.ms, None), claimed(ADDR_1));
}

#[test]
fn first_claim_rounds_name_seeded_byte_delay_up() {
    // These SplitMix64 seeds draw 0, 1 and 255 respectively on their first step.
    for (name, delay_ms) in [(558, 0), (196, 1), (259, 153)] {
        let name = IsoName::from_raw(name);
        let tx = Some(build_address_claim_frame(name, ADDR_1));
        for start in [0, STARTING_TIME] {
            let mut engine =
                AddressClaimEngine::new(name, AddressClaimStrategy::Fixed { preferred: ADDR_1 })
                    .unwrap();
            let first = engine.poll(start, None);
            let pending = ClaimOutput {
                tx,
                wake_at_ms: None,
                ..waiting_claim(ADDR_1, 0)
            };
            if delay_ms == 0 {
                assert_eq!(first, pending);
            } else {
                let send_at = start + delay_ms;
                assert_eq!(first, waiting_claim(ADDR_1, send_at));
                assert_eq!(engine.poll(send_at - 1, None), first);
                assert_eq!(engine.poll(send_at, None), pending);
            }
        }
    }
}

#[test]
fn cannot_claim_waits_to_send_and_starts_retry_only_after_tx_sent() {
    let name = Name::default().0;
    let mut engine = AddressClaimEngine::new(
        name,
        AddressClaimStrategy::SelfConfigurable { addresses: &[] },
    )
    .unwrap();
    let output = engine.poll(STARTING_TIME, None);
    assert_eq!(output.tx, None);
    let send_at = output.wake_at_ms.expect("Cannot Claim has a send deadline");
    assert!((1..=153).contains(&(send_at - STARTING_TIME)));
    assert_eq!(engine.poll(send_at - 1, None), cannot_claim(None, send_at));

    let pending = ClaimOutput {
        tx: Some(build_address_claim_frame(name, NULL_ADDR_254)),
        wake_at_ms: None,
        ..cannot_claim(None, send_at)
    };
    assert_eq!(engine.poll(send_at, None), pending);
    let sent_at = send_at + 300;
    assert_eq!(engine.poll(sent_at, None), pending);
    let retry_at = sent_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS);
    assert_eq!(engine.tx_sent(sent_at), cannot_claim(None, retry_at));
    assert_eq!(
        engine.poll(retry_at - 1, None),
        cannot_claim(None, retry_at)
    );
}

#[test]
fn test_addr_claim_machine_with_claiming_rx_different_sa() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_preferred = ADDR_2;
    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // If it's a conflict situation, their_inst must win.
    assert!(their_inst.preferred_addr != my_inst.preferred_addr); // not the same addr
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    // Start
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    timer.tick(10);
    // Despite the rx with lower name, there is no conflict due to the different preferred_addr.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        waiting_claim(my_preferred, deadline_ms)
    );

    timer.tick(240);
    // Claiming's done. Targeted address has been obtained.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claimed(my_preferred)
    );
}

#[test]
fn test_addr_claim_machine_aac_with_conflict_we_win() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_preferred = ADDR_1;
    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToLose,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    assert!(their_inst.can_frame_origin.id.pgn() == 60928); // claiming pgn
    assert!(their_inst.name.0 > my_inst.name.0); // we win
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    // Round started
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_origin,
            deadline_ms
        }
    );

    timer.tick(10);
    assert!(timer.ms == STARTING_TIME + 10);

    // Conflict -> same preferred_addr
    // * my_inst must win and resend her claiming_frame without resetting her deadline.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // Claiming frame is resent after a won conflict
    // * remaining 240 ms deadline.
    // * my_inst.claimer.state must be State::Claiming.
    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_origin,
            deadline_ms: 240 + timer.ms
        }
    );

    timer.tick(99);

    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_origin,
            deadline_ms: 141 + timer.ms
        }
    );

    timer.tick(240);

    // Claiming's done. Targeted address has been obtained.
    // `None` and not `their_rx`: the driver clears `rx` once consumed, so a
    // frame is never handed to `poll` twice.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, None),
        claimed(my_inst.preferred_addr)
    );
}

#[test]
fn test_addr_claim_machine_aac_with_conflict_we_lose_and_no_addr_available() {
    let my_strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_3 };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_3 };
    let mut their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );

    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // we lose
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    // Start
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(
            my_inst.can_frame_origin,
            my_inst.preferred_addr,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );

    timer.tick(1);
    let deadline_ms = timer.ms + CLAIM_DELAY_MS as u64;

    let expected_next_addr = my_inst.preferred_addr + 1;
    let expected_canframe = build_address_claim_frame(my_inst.name.0, expected_next_addr);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claiming(expected_canframe, expected_next_addr, deadline_ms)
    );

    // count of tested addr
    let mut tested_addr: u16 = 1;

    while tested_addr < CLAIMABLE_COUNT as u16 {
        their_inst.can_frame_next = Some(build_address_claim_frame(
            their_inst.name.0,
            ((my_inst.preferred_addr as u16 + tested_addr) % CLAIMABLE_COUNT as u16) as u8,
        ));

        // this is the last addr available, next will return None.
        if tested_addr == 251 {
            let expected_canframe =
                build_address_claim_frame(my_inst.name.0, address::NULL_ADDR_254);
            let output = my_inst
                .claimer
                .poll(timer.ms, their_inst.can_frame_next.as_ref());
            let send_at = output.wake_at_ms.unwrap();
            assert_eq!(output, cannot_claim(None, send_at));
            assert_eq!(
                my_inst.claimer.poll(send_at, None),
                cannot_claim(
                    Some(expected_canframe),
                    send_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS)
                )
            );

            break;
        }

        let expected_next_addr: u16 =
            (my_inst.preferred_addr as u16 + tested_addr + 1) % CLAIMABLE_COUNT as u16;

        assert!(expected_next_addr < CLAIMABLE_COUNT as u16);

        let expected_canframe = build_address_claim_frame(my_inst.name.0, expected_next_addr as u8);

        assert_eq!(
            my_inst
                .claimer
                .poll(timer.ms, their_inst.can_frame_next.as_ref(),),
            claiming(expected_canframe, expected_next_addr as u8, deadline_ms)
        );

        tested_addr += 1;
    }
}

#[test]
fn test_addr_claim_machine_aac_with_conflict_we_lose() {
    let my_preferred = ADDR_3;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_preferred = ADDR_3;
    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // we lose
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    // Start
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );

    timer.tick(10);
    my_inst.can_frame_next = Some(build_address_claim_frame(
        my_inst.name.0,
        my_inst.preferred_addr + 1,
    ));
    let deadline_ms = timer.ms + CLAIM_DELAY_MS as u64;

    let captured_claim = my_inst.claimer.poll(timer.ms, their_rx);

    assert_ne!(
        captured_claim,
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );
    assert_eq!(
        captured_claim,
        claiming(
            my_inst.can_frame_next.expect("must be valid"),
            my_inst.preferred_addr + 1,
            deadline_ms
        )
    );

    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_next.expect("must be valid"),
            deadline_ms
        }
    );

    timer.tick(250);
    // Claiming's done. Next targeted address has been obtained.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claimed(my_inst.preferred_addr + 1)
    );

    assert!(timer.ms == STARTING_TIME + 260);
}

#[test]
fn test_addr_claim_machine_non_aac_fixed_addr_we_lose() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };

    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_preferred = ADDR_1;
    let their_strategy = AddressClaimStrategy::Fixed {
        preferred: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // we lose
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    // Start
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );

    timer.tick(45);
    // Inject conflict claiming frame.
    // * we lose
    // * there is no other addr available
    let expected_frame = build_address_claim_frame(my_inst.name.0, address::NULL_ADDR_254);
    let output = my_inst.claimer.poll(timer.ms, their_rx);
    let send_at = output.wake_at_ms.unwrap();
    assert!((1..=MAX_RANDOM_DELAY_MS).contains(&(send_at - timer.ms)));
    assert_eq!(output, cannot_claim(None, send_at));
    assert_eq!(
        my_inst.claimer.poll(send_at - 1, None),
        cannot_claim(None, send_at)
    );
    assert_eq!(
        my_inst.claimer.poll(send_at, None),
        cannot_claim(
            Some(expected_frame),
            send_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS)
        )
    );
}

#[test]
fn test_addr_claim_machine_non_aac_self_config_strategy_with_conflict_we_lose() {
    let my_preferred = &[ADDR_3, ADDR_1, ADDR_2, ADDR_4];
    let my_strategy = AddressClaimStrategy::SelfConfigurable {
        addresses: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );
    my_inst.can_frame_next = Some(build_address_claim_frame(my_inst.name.0, ADDR_1));

    let their_preferred = &[ADDR_3, ADDR_2, ADDR_1, ADDR_4];
    let their_strategy = AddressClaimStrategy::SelfConfigurable {
        addresses: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // we lose
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct beginning state
    assert!(timer.ms == STARTING_TIME);

    //Start
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, their_rx),
        claiming(
            my_inst.can_frame_origin,
            ADDR_3,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );

    timer.tick(45);
    let deadline_ms = timer.ms + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claiming(my_inst.can_frame_next.unwrap(), ADDR_1, deadline_ms)
    );

    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_next.unwrap(),
            deadline_ms
        }
    );

    timer.tick(250);
    // Claiming's done. Targeted address has been obtained.
    assert_eq!(my_inst.claimer.poll(timer.ms, their_rx), claimed(ADDR_1));
    assert!(timer.ms == STARTING_TIME + 295);
}

#[test]
fn test_addr_claim_machine_aac_disturbed_with_no_effect() {
    // The aim of this test is to confirm that a non claiming frame is correctly ignored.

    // build the tested instance
    // * AAC: yes
    // * preferred: ADDR_3
    // * conflict design: normal
    // * claiming frame: yes
    let my_preferred = ADDR_3;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    // build a non disturbing frame
    // * AAC: yes
    // * preferred: ADDR_3
    // * conflict design: built to win
    // * claiming frame: no
    let their_preferred = ADDR_3;
    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: their_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Normal,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions
    assert!(their_inst.name.0 < my_inst.name.0); // we lose
    assert!(their_inst.preferred_addr == my_inst.preferred_addr); // conflict but != claiming frame
    assert_eq!(my_inst.claimer.state, State::Unclaimed); // correct starting state
    assert!(timer.ms == STARTING_TIME);

    // Starting test.
    // * claiming address: ADDR_3
    // * rx: None
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // Send a non-claiming frame on the same addr.
    // * rx: their_rx
    timer.tick(10);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        waiting_claim(my_preferred, deadline_ms)
    );

    // Timer advance of 239 to reach deadline == 1;
    timer.tick(239);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        waiting_claim(my_preferred, deadline_ms)
    );

    // Claiming's done. Targeted address has been obtained.
    timer.tick(1);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claimed(my_inst.preferred_addr)
    );
}

//==================================================================================ISO_REQUEST

/// A request arriving before the campaign starts it. The Address Claim that
/// goes out is the answer, so no separate Cannot Claim is owed.
#[test]
fn test_iso_request_from_unclaimed_starts_the_campaign() {
    let my_strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_1 };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);

    let output = my_inst.claimer.poll(STARTING_TIME, Some(&request_rx));
    let send_at = output.wake_at_ms.unwrap();
    assert_eq!(output, waiting_claim(ADDR_1, send_at));
    assert_eq!(
        my_inst.claimer.poll(send_at, None),
        claiming(
            my_inst.can_frame_origin,
            ADDR_1,
            send_at + u64::from(CLAIM_DELAY_MS)
        )
    );
}

/// An initial Cannot Claim answers a request without scheduling a second frame.
#[test]
fn test_a_strategy_with_no_claimable_address_answers_cannot_claim() {
    // Built without `Instance`: an empty address list has no preferred address.
    let name = Name::default().0;
    let strategy = AddressClaimStrategy::SelfConfigurable { addresses: &[] };
    let mut engine =
        TestEngine(AddressClaimEngine::new(name, strategy).expect("SAC name, SAC strategy"));

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let delayed = engine.poll(STARTING_TIME, Some(&request_rx));
    let send_at = delayed.wake_at_ms.unwrap();
    assert_eq!(delayed, cannot_claim(None, send_at));
    assert_eq!(engine.poll(send_at - 1, Some(&request_rx)), delayed);
    let expected_frame = build_address_claim_frame(name, address::NULL_ADDR_254);
    let retry_at = send_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS);
    assert_eq!(
        engine.poll(send_at, Some(&request_rx)),
        cannot_claim(Some(expected_frame), retry_at)
    );
    assert_eq!(
        engine.poll(retry_at - 1, None),
        cannot_claim(None, retry_at)
    );

    // The strategy is still empty: its retry sends another delayed Cannot Claim.
    let next = engine.poll(retry_at, None);
    let send_at = next.wake_at_ms.unwrap();
    assert!((1..=MAX_RANDOM_DELAY_MS).contains(&(send_at - retry_at)));
    assert_eq!(next, cannot_claim(None, send_at));
    assert_eq!(engine.poll(send_at, None).tx, Some(expected_frame));
}

/// Regression: a stream of requests arriving from the very first poll must not
/// keep the node addressless.
///
/// The runner reads the bus before its timer, so a request must neither move
/// the first-send deadline nor postpone acquisition.
#[test]
fn test_continuous_requests_from_unclaimed_do_not_starve_the_first_claim() {
    let my_strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_1 };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let output = my_inst.claimer.poll(STARTING_TIME, Some(&request_rx));
    let send_at = output.wake_at_ms.unwrap();
    for now in STARTING_TIME..send_at {
        assert_eq!(
            my_inst.claimer.poll(now, Some(&request_rx)),
            waiting_claim(ADDR_1, send_at)
        );
    }

    let deadline = send_at + u64::from(CLAIM_DELAY_MS);
    assert_eq!(
        my_inst.claimer.poll(send_at, Some(&request_rx)),
        claiming(my_inst.can_frame_origin, ADDR_1, deadline)
    );
    assert_eq!(
        my_inst.claimer.poll(deadline, Some(&request_rx)),
        defending(my_inst.can_frame_origin, ADDR_1)
    );
}

#[test]
fn non_global_claim_does_not_affect_arbitration() {
    let preferred = 42;
    let strategy = AddressClaimStrategy::Fixed { preferred };
    let my_name = IsoName::from_raw(2);
    let mut engine = TestEngine(AddressClaimEngine::new(my_name, strategy).unwrap());
    let my_claim = build_address_claim_frame(my_name, preferred);
    let peer_claim = build_address_claim_frame(IsoName::from_raw(1), preferred);
    let non_global_claim = CanFrame {
        id: CanIdBuilder::new(CLAIM_PGN_60928, preferred)
            .to_destination(7)
            .with_priority(peer_claim.id.priority())
            .build()
            .unwrap(),
        ..peer_claim
    };
    let deadline_ms = STARTING_TIME + u64::from(CLAIM_DELAY_MS);

    assert_eq!(
        engine.start_at(STARTING_TIME, None),
        claiming(my_claim, preferred, deadline_ms)
    );
    assert_eq!(
        engine.poll(STARTING_TIME + 1, Some(&non_global_claim)),
        waiting_claim(preferred, deadline_ms)
    );
    assert_eq!(engine.poll(deadline_ms, None), claimed(preferred));
    assert_eq!(
        engine.poll(deadline_ms + 1, Some(&non_global_claim)),
        claimed(preferred)
    );

    let directed_request = build_request_frame(preferred, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(
        engine.poll(deadline_ms + 2, Some(&directed_request)),
        defending(my_claim, preferred)
    );

    let now_ms = deadline_ms + 3;
    let output = engine.poll(now_ms, Some(&peer_claim));
    let send_at = output.wake_at_ms.unwrap();
    assert_eq!(output, cannot_claim(None, send_at));
    assert_eq!(
        engine.poll(send_at, None),
        cannot_claim(
            Some(build_address_claim_frame(my_name, NULL_ADDR_254)),
            send_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS),
        )
    );
}

#[test]
fn test_iso_request_while_claiming_resends_current_claim() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);

    // Start
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // Pre-conditions
    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_origin,
            deadline_ms
        }
    );

    timer.tick(10);
    let request_rx = build_request_frame(my_preferred, CLAIM_PGN_60928, REQUEST_PGN_LEN);

    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&request_rx)),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // The deadline is not rearmed by an answer.
    assert_eq!(
        my_inst.claimer.state,
        State::Claiming {
            frame: my_inst.can_frame_origin,
            deadline_ms
        }
    );

    timer.tick(240);
    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));
}

#[test]
fn test_iso_request_while_claimed_resends_current_claim() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);

    // Reach the Claimed state.
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));

    // Pre-conditions
    assert_eq!(
        my_inst.claimer.state,
        State::Claimed {
            frame: my_inst.can_frame_origin
        }
    );

    // A globally broadcast request is answered with the current claim.
    let global_request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&global_request_rx)),
        defending(my_inst.can_frame_origin, my_preferred)
    );

    // A request addressed to us is answered the same way.
    let addressed_request_rx = build_request_frame(my_preferred, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&addressed_request_rx)),
        defending(my_inst.can_frame_origin, my_preferred)
    );

    // No deadline is created by an answer.
    assert_eq!(
        my_inst.claimer.state,
        State::Claimed {
            frame: my_inst.can_frame_origin
        }
    );
}

#[test]
fn test_iso_request_from_cannot_claim_answers_cannot_claim() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    my_inst.claimer.start_at(STARTING_TIME, None);
    let send_at = my_inst
        .claimer
        .poll(STARTING_TIME, their_rx)
        .wake_at_ms
        .unwrap();
    let retry_at = send_at + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS);
    let expected_frame = build_address_claim_frame(my_inst.name.0, NULL_ADDR_254);
    assert_eq!(
        my_inst.claimer.poll(send_at, None),
        cannot_claim(Some(expected_frame), retry_at)
    );

    let directed = build_request_frame(NULL_ADDR_254, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let global = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let reply = my_inst.claimer.poll(send_at + 10, Some(&directed));
    let reply_at = reply.wake_at_ms.unwrap();
    assert!((1..=MAX_RANDOM_DELAY_MS).contains(&(reply_at - (send_at + 10))));
    assert_eq!(reply, cannot_claim(None, reply_at));
    assert_eq!(my_inst.claimer.poll(reply_at - 1, Some(&global)), reply);
    assert_eq!(
        my_inst.claimer.0.poll(reply_at, Some(&global)),
        cannot_claim(Some(expected_frame), retry_at)
    );
    // Even a slow response TX does not restart the retry timer.
    assert_eq!(
        my_inst.claimer.tx_sent(reply_at + 100),
        cannot_claim(None, retry_at)
    );
    assert_eq!(
        my_inst.claimer.poll(retry_at - 1, None),
        cannot_claim(None, retry_at)
    );
    assert_eq!(
        my_inst.claimer.poll(retry_at, None),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            retry_at + u64::from(CLAIM_DELAY_MS)
        )
    );
}

#[test]
fn test_iso_request_is_ignored_when_not_for_us() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);

    // Reach the Claimed state.
    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            STARTING_TIME + CLAIM_DELAY_MS as u64
        )
    );
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));

    // Pre-conditions: ADDR_2 is neither ours nor the broadcast address.
    const _: () = assert!(ADDR_2 != ADDR_1 && ADDR_2 != GLOBAL);

    // Addressed to another node.
    let other_node_rx = build_request_frame(ADDR_2, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&other_node_rx)),
        claimed(my_preferred)
    );

    // Requesting another PGN than the address claim.
    let other_pgn_rx = build_request_frame(GLOBAL, COMMAND_ADDR_65240, REQUEST_PGN_LEN);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&other_pgn_rx)),
        claimed(my_preferred)
    );

    // Truncated payload: the requested PGN cannot be read.
    let truncated_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN - 1);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&truncated_rx)),
        claimed(my_preferred)
    );

    assert_eq!(
        my_inst.claimer.state,
        State::Claimed {
            frame: my_inst.can_frame_origin
        }
    );
}

#[test]
fn test_iso_request_payload_padding_is_not_part_of_the_pgn() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);

    let mut timer = ClockTest::new(STARTING_TIME);

    // Pre-conditions: three PGN bytes, then J1939 padding.
    assert_eq!(request_rx.data[0..3], [0x00, 0xEE, 0x00]);
    assert_eq!(request_rx.data[3..8], [0xFF; 5]);

    // Reach the Claimed state, where a request is answered with the claim.
    my_inst.claimer.start_at(timer.ms, None);
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));

    // Reading a fourth byte would drown the PGN in the padding, and the request
    // would go unanswered.
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&request_rx)),
        defending(my_inst.can_frame_origin, my_preferred)
    );
}

//==================================================================================LIVENESS
// The deadline must survive traffic. Every case below hammers the engine with
// frames it has to answer and checks it still reaches the next state on time.

/// A request answered on every single poll must not postpone the acquisition.
#[test]
fn test_a_request_on_every_poll_does_not_starve_the_claim() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let mut timer = ClockTest::new(STARTING_TIME);
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;

    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // 24 answered requests inside the 250 ms window: every one re-emits the
    // claim, none of them touches the deadline.
    for _ in 0..24 {
        timer.tick(10);
        assert_eq!(
            my_inst.claimer.poll(timer.ms, Some(&request_rx)),
            claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
        );
    }

    // The 250 ms are up. The request is still there, and the address is still won.
    timer.tick(10);
    assert!(timer.ms >= deadline_ms);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, Some(&request_rx)),
        defending(my_inst.can_frame_origin, my_preferred)
    );
}

/// A rival we beat, claiming on every poll, must not starve the acquisition either.
#[test]
fn test_continuous_we_win_conflicts_do_not_starve_the_claim() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToLose,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    assert!(their_inst.name.0 > my_inst.name.0); // we win every round

    let mut timer = ClockTest::new(STARTING_TIME);
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;

    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    for _ in 0..24 {
        timer.tick(10);
        assert_eq!(
            my_inst.claimer.poll(timer.ms, their_rx),
            claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
        );
    }

    timer.tick(10);
    assert!(timer.ms >= deadline_ms);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        defending(my_inst.can_frame_origin, my_preferred)
    );
}

/// A request arriving on every poll must not postpone the Cannot Claim retry.
#[test]
fn test_a_request_on_every_poll_does_not_starve_the_cannot_claim_retry() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );

    my_inst.claimer.start_at(STARTING_TIME, None);
    let send_at = my_inst
        .claimer
        .poll(STARTING_TIME, Some(&their_inst.can_frame_origin))
        .wake_at_ms
        .unwrap();
    let retry_at = my_inst.claimer.poll(send_at, None).wake_at_ms.unwrap();
    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);

    // The reply would be due after the retry, so only the retry is advertised.
    for now in retry_at - 3..retry_at {
        assert_eq!(
            my_inst.claimer.poll(now, Some(&request_rx)),
            cannot_claim(None, retry_at)
        );
    }
    assert_eq!(
        my_inst.claimer.poll(retry_at, Some(&request_rx)),
        claiming(
            my_inst.can_frame_origin,
            my_preferred,
            retry_at + u64::from(CLAIM_DELAY_MS)
        )
    );
}

/// A loss landing exactly on the deadline outranks it: winning the wait does not
/// make the address ours if a better NAME took it in the same millisecond.
#[test]
fn test_a_lost_conflict_on_the_exact_deadline_outranks_it() {
    let my_preferred = ADDR_3;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );
    let their_rx = Some(&their_inst.can_frame_origin);

    assert!(their_inst.name.0 < my_inst.name.0); // we lose

    let mut timer = ClockTest::new(STARTING_TIME);
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;

    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    // Land on the deadline to the millisecond.
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(timer.ms, deadline_ms);

    // The next address is claimed, not the contested one.
    let expected_frame = build_address_claim_frame(my_inst.name.0, my_preferred + 1);
    assert_eq!(
        my_inst.claimer.poll(timer.ms, their_rx),
        claiming(
            expected_frame,
            my_preferred + 1,
            timer.ms + CLAIM_DELAY_MS as u64
        )
    );

    // And the contested address was never handed out.
    assert_eq!(my_inst.claimer.claimed_address(), None);
}

/// The axes are independent: a request landing on the deadline yields a frame to
/// emit *and* the acquired address in the same output.
#[test]
fn test_a_request_on_the_deadline_yields_both_a_frame_and_the_address() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;

    assert_eq!(
        my_inst.claimer.start_at(timer.ms, None),
        claiming(my_inst.can_frame_origin, my_preferred, deadline_ms)
    );

    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(timer.ms, deadline_ms);

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let output = my_inst.claimer.poll(timer.ms, Some(&request_rx));

    // Under `ClaimAction` this frame was lost: one variant could not say both.
    assert_eq!(output.tx, Some(my_inst.can_frame_origin));
    assert_eq!(output.status, ClaimStatus::Claimed(my_preferred));
    assert_eq!(output.wake_at_ms, None);
}

/// A held address with a quiet bus has no deadline at all.
#[test]
fn test_claimed_without_activity_has_no_deadline() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let mut timer = ClockTest::new(STARTING_TIME);

    my_inst.claimer.start_at(timer.ms, None);
    timer.tick(CLAIM_DELAY_MS as u64);
    assert_eq!(my_inst.claimer.poll(timer.ms, None), claimed(my_preferred));

    // Hours later, still nothing to wake up for: only a frame can change this.
    timer.tick(6 * 3600 * 1000);
    let output = my_inst.claimer.poll(timer.ms, None);
    assert_eq!(output.tx, None);
    assert_eq!(output.wake_at_ms, None);
    assert_eq!(output.status, ClaimStatus::Claimed(my_preferred));
}

/// Deadlines are built with `saturating_add`: a clock reading at the very end of
/// the `u64` range pins them instead of overflowing.
#[test]
fn test_deadlines_near_u64_max_do_not_panic() {
    let my_preferred = ADDR_1;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let now_ms = u64::MAX - 10;

    assert_eq!(
        my_inst.claimer.poll(now_ms, None),
        waiting_claim(my_preferred, u64::MAX)
    );
    assert_eq!(
        my_inst.claimer.poll(u64::MAX - 1, None),
        waiting_claim(my_preferred, u64::MAX)
    );
    assert_eq!(
        my_inst.claimer.poll(u64::MAX, None),
        claiming(my_inst.can_frame_origin, my_preferred, u64::MAX)
    );

    // Pinned at the maximum, and still reachable.
    assert_eq!(my_inst.claimer.poll(u64::MAX, None), claimed(my_preferred));

    // The Cannot Claim retry saturates the same way.
    let fixed_strategy = AddressClaimStrategy::Fixed {
        preferred: my_preferred,
    };
    let mut fixed_inst = Instance::new(
        fixed_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );
    let rival = Instance::new(
        fixed_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );

    fixed_inst.claimer.start_at(now_ms, None);
    let expected_frame = build_address_claim_frame(fixed_inst.name.0, address::NULL_ADDR_254);
    assert_eq!(
        fixed_inst
            .claimer
            .poll(now_ms, Some(&rival.can_frame_origin)),
        cannot_claim(None, u64::MAX)
    );
    assert_eq!(
        fixed_inst.claimer.poll(u64::MAX, None),
        cannot_claim(Some(expected_frame), u64::MAX)
    );
}

/// `status` and `claimed_address()` are two views of the same state and must
/// never disagree, whatever the step.
#[test]
fn test_status_and_claimed_address_never_disagree() {
    let my_preferred = ADDR_3;
    let my_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let mut my_inst = Instance::new(
        my_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::Normal,
    );

    let their_strategy = AddressClaimStrategy::Arbitrary {
        preferred: my_preferred,
    };
    let their_inst = Instance::new(
        their_strategy,
        CanFrameClass::Claiming,
        ConflictPriority::BuiltToWin,
    );

    let request_rx = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let mut timer = ClockTest::new(STARTING_TIME);

    // A script covering every state: start, wait, acquire, answer, lose, requeue.
    let script: [Option<&CanFrame>; 6] = [
        None,
        None,
        None,
        Some(&request_rx),
        Some(&their_inst.can_frame_origin),
        None,
    ];

    for rx in script {
        let output = my_inst.claimer.poll(timer.ms, rx);
        assert_eq!(
            output.status.claimed_address(),
            my_inst.claimer.claimed_address(),
            "status {:?} disagrees with claimed_address()",
            output.status
        );
        timer.tick(CLAIM_DELAY_MS as u64);
    }
}

//==================================================================================LOOPBACK
// A node holding several NAMEs feeds each engine the frames its siblings emit.

const AAC_LOW_NAME: u64 = 0x8000_0000_0000_0001;
const AAC_HIGH_NAME: u64 = 0x8000_0000_0000_0002;

#[test]
fn test_own_claim_echoed_back_has_no_effect() {
    let name = IsoName::from_raw(AAC_LOW_NAME);
    let mut engine =
        AddressClaimEngine::new(name, AddressClaimStrategy::Arbitrary { preferred: ADDR_3 })
            .unwrap();
    let own = build_address_claim_frame(name, ADDR_3);
    let deadline_ms = STARTING_TIME + CLAIM_DELAY_MS as u64;

    assert_eq!(first_tx_at(&mut engine, STARTING_TIME, None).tx, Some(own));
    engine.tx_sent(STARTING_TIME);

    // Echoed while claiming: no defence, no move, deadline untouched.
    assert_eq!(
        engine.poll_local(STARTING_TIME + 1, &own),
        waiting_claim(ADDR_3, deadline_ms)
    );
    assert_eq!(engine.poll(deadline_ms, None), claimed(ADDR_3));
    // Echoed once held: still nothing.
    assert_eq!(engine.poll_local(deadline_ms + 1, &own), claimed(ADDR_3));
    let request = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(
        engine.poll_local(deadline_ms + 2, &request),
        defending(own, ADDR_3)
    );
}

/// Two local engines aiming at the same address, each frame delivered to the
/// other the way the runner does it: they settle on distinct addresses.
#[test]
fn test_sibling_engines_converge_through_loopback() {
    let low = IsoName::from_raw(AAC_LOW_NAME);
    let high = IsoName::from_raw(AAC_HIGH_NAME);
    let strategy = AddressClaimStrategy::Arbitrary { preferred: ADDR_3 };
    let mut engines = [
        AddressClaimEngine::new(high, strategy).unwrap(),
        AddressClaimEngine::new(low, strategy).unwrap(),
    ];
    let [high_at, low_at] = engines.each_mut().map(|engine| {
        let output = engine.poll(STARTING_TIME, None);
        assert_eq!(output.tx, None);
        output.wake_at_ms.unwrap()
    });
    assert!(low_at < high_at, "these NAMEs use different initial delays");

    let low_claim = engines[1].poll(low_at, None).tx.unwrap();
    engines[1].tx_sent(low_at);
    // A better NAME before our first TX does not change the candidate or delay.
    assert_eq!(
        engines[0].poll(low_at, Some(&low_claim)),
        waiting_claim(ADDR_3, high_at)
    );
    let high_claim = engines[0].poll(high_at, None).tx.unwrap();
    assert_eq!(high_claim.id.source_address(), ADDR_3);
    engines[0].tx_sent(high_at);

    let defence = engines[1].poll(high_at, Some(&high_claim));
    assert_eq!(defence.tx, Some(low_claim));
    engines[1].tx_sent(high_at);
    let fallback = engines[0].poll(high_at, defence.tx.as_ref()).tx.unwrap();
    assert_eq!(fallback.id.source_address(), ADDR_3 + 1);
    engines[0].tx_sent(high_at);
    assert_eq!(engines[1].poll(high_at, Some(&fallback)).tx, None);

    let after = high_at + u64::from(CLAIM_DELAY_MS);
    assert_eq!(engines[1].poll(after, None), claimed(ADDR_3));
    assert_eq!(engines[0].poll(after, None), claimed(ADDR_3 + 1));
}

#[test]
fn same_name_claim_from_bus_or_queued_sibling_cancels_the_first_send() {
    let name = IsoName::from_raw(42);
    let own = build_address_claim_frame(name, ADDR_1);
    let duplicate = build_address_claim_frame(name, ADDR_2);
    let cannot = build_address_claim_frame(name, NULL_ADDR_254);
    for queued in [false, true] {
        let mut engine =
            AddressClaimEngine::new(name, AddressClaimStrategy::Fixed { preferred: ADDR_1 })
                .unwrap();
        let first = engine.poll(0, None);
        let send_at = first.wake_at_ms.unwrap();
        assert_eq!(engine.poll_local(send_at - 1, &own), first);
        assert_eq!(engine.poll(send_at - 1, Some(&cannot)), first);
        let output = if queued {
            engine.poll_with_loopback(send_at, None, false, [&duplicate].into_iter())
        } else {
            engine.poll(send_at - 1, Some(&duplicate))
        };
        let silent = ClaimOutput {
            tx: None,
            status: ClaimStatus::NameConflict,
            wake_at_ms: None,
            event: None,
        };
        assert_eq!(
            output,
            ClaimOutput {
                event: Some(ClaimEvent::NameConflict),
                ..silent
            }
        );
        assert_eq!(engine.poll(send_at + 1, None), silent);
    }
}

#[test]
fn external_same_name_claim_at_deadline_prevents_acquisition() {
    let name = IsoName::from_raw(42);
    let mut engine =
        AddressClaimEngine::new(name, AddressClaimStrategy::Fixed { preferred: 42 }).unwrap();
    let own = first_tx_at(&mut engine, STARTING_TIME, None).tx.unwrap();
    engine.tx_sent(STARTING_TIME);

    let at = STARTING_TIME + u64::from(CLAIM_DELAY_MS);
    let cannot = build_address_claim_frame(name, NULL_ADDR_254);
    assert_eq!(engine.poll(at - 1, Some(&cannot)), waiting_claim(42, at));

    let output = engine.poll(at, Some(&own));
    let silent = ClaimOutput {
        tx: None,
        status: ClaimStatus::NameConflict,
        wake_at_ms: None,
        event: None,
    };
    assert_eq!(
        output,
        ClaimOutput {
            event: Some(ClaimEvent::NameConflict),
            ..silent
        }
    );
    assert_eq!(engine.claimed_address(), None);
    assert_eq!(engine.commanded(at + 1, 80), silent);
    let request = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    assert_eq!(engine.poll(at + 10_000, Some(&request)), silent);
}

fn held_fixed() -> AddressClaimEngine<'static> {
    let mut engine = AddressClaimEngine::new(
        IsoName::from_raw(42),
        AddressClaimStrategy::Fixed { preferred: 42 },
    )
    .unwrap();
    assert!(first_tx_at(&mut engine, STARTING_TIME, None).tx.is_some());
    engine.tx_sent(STARTING_TIME);
    assert_eq!(engine.poll(STARTING_TIME + 250, None), claimed(42));
    engine
}

#[test]
fn claimed_same_name_signals_independently_of_rate_limited_defence() {
    let mut engine = held_fixed();
    let name = IsoName::from_raw(42);
    let defence = build_address_claim_frame(name, 42);
    let cannot = build_address_claim_frame(name, NULL_ADDR_254);
    let duplicate = Some(ClaimEvent::NameConflict);

    assert_eq!(engine.poll(STARTING_TIME + 251, Some(&cannot)), claimed(42));
    // The identical frame came from the bus, not the local loopback.
    assert_eq!(
        engine.poll(STARTING_TIME + 252, Some(&defence)),
        ClaimOutput {
            event: duplicate,
            ..defending(defence, 42)
        }
    );
    assert_eq!(engine.tx_sent(STARTING_TIME + 300), claimed(42));
    for (time, source) in [(301, 43), (548, 252), (549, 253)] {
        let conflict = build_address_claim_frame(name, source);
        assert_eq!(
            engine.poll(STARTING_TIME + time, Some(&conflict)),
            ClaimOutput {
                event: duplicate,
                ..claimed(42)
            }
        );
    }
    assert_eq!(engine.poll(STARTING_TIME + 550, Some(&cannot)), claimed(42));
    assert_eq!(
        engine.poll(STARTING_TIME + 550, Some(&defence)),
        ClaimOutput {
            event: duplicate,
            ..defending(defence, 42)
        }
    );
    assert_eq!(engine.claimed_address(), Some(42));
}

#[test]
fn commanded_address_confirms_once_without_restarting_or_queueing() {
    let mut engine = held_fixed();
    for address in [42, 252, 253, 254, 255] {
        assert_eq!(engine.commanded(STARTING_TIME + 251, address), claimed(42));
    }

    let offer = engine.commanded(STARTING_TIME + 252, 251);
    let frame = build_address_claim_frame(IsoName::from_raw(42), 251);
    assert_eq!(
        offer,
        ClaimOutput {
            tx: Some(frame),
            wake_at_ms: None,
            ..waiting_claim(251, 0)
        }
    );
    assert_eq!(
        engine.tx_sent(STARTING_TIME + 300),
        waiting_claim(251, STARTING_TIME + 550)
    );
    assert_eq!(
        engine.commanded(STARTING_TIME + 301, 251),
        waiting_claim(251, STARTING_TIME + 550)
    );
    assert_eq!(
        engine.commanded(STARTING_TIME + 549, 80),
        waiting_claim(251, STARTING_TIME + 550)
    );
    assert_eq!(
        engine.commanded(STARTING_TIME + 550, 81),
        ClaimOutput {
            event: Some(ClaimEvent::CommandedAddressAcquired(251)),
            ..claimed(251)
        }
    );
    assert_eq!(engine.poll(STARTING_TIME + 551, None), claimed(251));
    assert_eq!(engine.commanded(STARTING_TIME + 552, 251), claimed(251));
}

#[test]
fn commanded_address_cancels_cannot_claim_until_tx_is_returned() {
    for handed_to_driver in [false, true] {
        let name = IsoName::from_raw(42);
        let mut engine = held_fixed();
        let loss = build_address_claim_frame(IsoName::from_raw(1), 42);
        let lost_at = STARTING_TIME + 251;
        let pending = engine.poll(lost_at, Some(&loss));
        let send_at = pending.wake_at_ms.unwrap();
        assert_eq!(pending, cannot_claim(None, send_at));
        assert_eq!(engine.commanded(send_at - 1, 252), pending);
        if handed_to_driver {
            let tx = engine.poll(send_at, None);
            assert_eq!(tx.tx, Some(build_address_claim_frame(name, NULL_ADDR_254)));
            // Valid, but too late to cancel: the caller already owes this TX.
            assert_eq!(engine.commanded(send_at, 0), tx);
            engine.tx_sent(send_at);
        }
        let attempt = engine.commanded(send_at, 0);
        assert_eq!(attempt.status, ClaimStatus::Claiming(0));
        assert_eq!(attempt.tx, Some(build_address_claim_frame(name, 0)));
        assert_eq!(attempt.event, None);
        engine.tx_sent(send_at);
        assert_eq!(
            engine.poll(send_at + u64::from(CLAIM_DELAY_MS), None),
            ClaimOutput {
                event: Some(ClaimEvent::CommandedAddressAcquired(0)),
                ..claimed(0)
            }
        );
    }
}

#[test]
fn commanded_address_loss_at_deadline_returns_to_fixed_preference() {
    let mut engine = held_fixed();
    assert_eq!(engine.commanded(STARTING_TIME + 251, 80).event, None);
    engine.tx_sent(STARTING_TIME + 251);
    let loss = build_address_claim_frame(IsoName::from_raw(1), 80);
    let fallback = engine.poll(STARTING_TIME + 501, Some(&loss));
    assert_eq!(fallback.status, ClaimStatus::Claiming(42));
    assert_eq!(
        fallback.tx,
        Some(build_address_claim_frame(IsoName::from_raw(42), 42))
    );
    assert_eq!(fallback.event, None);
    engine.tx_sent(STARTING_TIME + 501);
    assert_eq!(engine.poll(STARTING_TIME + 751, None), claimed(42));
}

#[test]
fn commanded_address_loss_restarts_strategy_and_skips_lost_candidate() {
    let local = IsoName::from_raw(42);
    let mut engine = AddressClaimEngine::new(
        local,
        AddressClaimStrategy::SelfConfigurable {
            addresses: &[42, 55, 80, 80, 90],
        },
    )
    .unwrap();
    let rival = |address| build_address_claim_frame(IsoName::from_raw(1), address);
    first_tx_at(&mut engine, STARTING_TIME, None);
    engine.tx_sent(STARTING_TIME);
    assert_eq!(
        engine.poll(STARTING_TIME + 1, Some(&rival(42))).status,
        ClaimStatus::Claiming(55)
    );
    engine.tx_sent(STARTING_TIME + 1);
    assert_eq!(engine.poll(STARTING_TIME + 251, None), claimed(55));

    assert_eq!(
        engine.commanded(STARTING_TIME + 252, 80).status,
        ClaimStatus::Claiming(80)
    );
    engine.tx_sent(STARTING_TIME + 252);
    for (time, lost, next) in [(253, 80, 42), (254, 42, 55), (255, 55, 90)] {
        let fallback = engine.poll(STARTING_TIME + time, Some(&rival(lost)));
        assert_eq!(fallback.status, ClaimStatus::Claiming(next));
        assert_eq!(fallback.tx, Some(build_address_claim_frame(local, next)));
        assert_eq!(fallback.event, None);
        engine.tx_sent(STARTING_TIME + time);
    }
    assert_eq!(engine.poll(STARTING_TIME + 505, None), claimed(90));
}

#[test]
fn commanded_address_loss_skips_arbitrary_preference_and_wraps() {
    let local = IsoName::from_raw(AAC_HIGH_NAME);
    let preferred = address::MAX_CLAIMABLE;
    let mut engine =
        AddressClaimEngine::new(local, AddressClaimStrategy::Arbitrary { preferred }).unwrap();
    let rival = build_address_claim_frame(IsoName::from_raw(AAC_LOW_NAME), preferred);

    assert_eq!(
        first_tx_at(&mut engine, STARTING_TIME, None).status,
        ClaimStatus::Claiming(preferred)
    );
    engine.tx_sent(STARTING_TIME);
    assert_eq!(
        engine.poll(STARTING_TIME + 1, Some(&rival)).status,
        ClaimStatus::Claiming(0)
    );
    engine.tx_sent(STARTING_TIME + 1);
    assert_eq!(engine.poll(STARTING_TIME + 251, None), claimed(0));

    assert_eq!(
        engine.commanded(STARTING_TIME + 252, preferred).status,
        ClaimStatus::Claiming(preferred)
    );
    engine.tx_sent(STARTING_TIME + 252);
    let fallback = engine.poll(STARTING_TIME + 502, Some(&rival));
    assert_eq!(fallback.status, ClaimStatus::Claiming(0));
    assert_eq!(fallback.tx, Some(build_address_claim_frame(local, 0)));
    assert_eq!(fallback.event, None);
    engine.tx_sent(STARTING_TIME + 502);
    assert_eq!(engine.poll(STARTING_TIME + 752, None), claimed(0));
}

#[test]
fn harmless_pending_sibling_claims_do_not_postpone_commanded_confirmation() {
    let mut engine = held_fixed();
    let claim = engine.commanded(STARTING_TIME + 251, 80).tx.unwrap();
    engine.tx_sent(STARTING_TIME + 251);
    let request = build_request_frame(GLOBAL, CLAIM_PGN_60928, REQUEST_PGN_LEN);
    let pending = [
        build_address_claim_frame(IsoName::from_raw(1), 81),
        build_address_claim_frame(IsoName::from_raw(43), 80),
    ];
    assert_eq!(
        engine.poll_with_loopback(STARTING_TIME + 501, Some(&request), true, pending.iter()),
        ClaimOutput {
            event: Some(ClaimEvent::CommandedAddressAcquired(80)),
            ..defending(claim, 80)
        }
    );
}

#[test]
fn commanded_address_confirmation_can_accompany_a_defence() {
    let mut engine = held_fixed();
    let claim = engine.commanded(STARTING_TIME + 251, 80).tx.unwrap();
    engine.tx_sent(STARTING_TIME + 251);
    let weaker = build_address_claim_frame(IsoName::from_raw(43), 80);

    assert_eq!(
        engine.poll(STARTING_TIME + 501, Some(&weaker)),
        ClaimOutput {
            event: Some(ClaimEvent::CommandedAddressAcquired(80)),
            ..defending(claim, 80)
        }
    );
    assert_eq!(engine.tx_sent(STARTING_TIME + 501), claimed(80));
}
