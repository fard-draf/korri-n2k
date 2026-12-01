//! Drive both address runners against a bounded in-memory RX FIFO and one manual clock.
//! Pacing assertions use this reference timer, not a physical timer or bus.
use core::{
    cell::{Cell, RefCell},
    future::{poll_fn, Future},
    pin::pin,
    task::{Context, Poll, Waker},
};
use std::collections::VecDeque;

use korri_n2k::protocol::{
    constants::iso_delay::{CANNOT_CLAIM_RETRY_DELAY_MS, CLAIM_DELAY_MS},
    management::{
        address_claiming::{
            build_address_claim_frame, engine::AddressClaimEngine, AddressClaimStrategy,
        },
        address_manager::AddressManager,
        address_supervisor::{AddressService, SupervisorCommand},
        iso_name::IsoName,
    },
    transport::{
        can_frame::CanFrame,
        can_id::CanId,
        fast_packet::MAX_FAST_PACKET_PAYLOAD,
        traits::{
            can_bus::CanBus,
            korri_timer::{Clock, KorriTimer},
        },
    },
};

const NAME: IsoName = IsoName::from_raw(0x1234_5678);
const FIRST: u8 = 10;
const SECOND: u8 = 11;
const FP_PGN: u32 = 126720;
const PAYLOAD_LEN: usize = 200;
const READY_MS: u64 = 153 + CLAIM_DELAY_MS as u64;
const RX_CAP: usize = 3;

fn payload() -> [u8; MAX_FAST_PACKET_PAYLOAD] {
    core::array::from_fn(|i| i as u8)
}

fn fast_packet() -> SupervisorCommand {
    SupervisorCommand::SendPayload {
        pgn: FP_PGN,
        priority: 3,
        destination: Some(50),
        len: PAYLOAD_LEN,
        payload: payload(),
    }
}

fn data_frame(source: u8) -> CanFrame {
    CanFrame {
        id: CanId::builder(129025, source).build().unwrap(),
        data: [0; 8],
        len: 8,
    }
}

fn claim_request(destination: u8) -> CanFrame {
    CanFrame {
        id: CanId::builder(59904, 50)
            .to_destination(destination)
            .build()
            .unwrap(),
        data: [0, 0xEE, 0, 0, 0, 0, 0, 0],
        len: 3,
    }
}

fn lower_claim(source: u8) -> CanFrame {
    build_address_claim_frame(IsoName::from_raw(1), source)
}

struct ManualClock<'a>(&'a Cell<u64>, u64);

impl Clock for ManualClock<'_> {
    fn now_ms(&self) -> u64 {
        self.0.get() / self.1
    }
}

impl KorriTimer for ManualClock<'_> {
    async fn delay_ms(&mut self, millis: u32) {
        let at = self.0.get() + u64::from(millis) * self.1;
        poll_fn(|_| {
            if self.0.get() >= at {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

#[derive(Clone, Copy, Debug)]
struct Submission {
    frame: CanFrame,
    at: u64,
    after_rx: usize,
}

#[derive(Default)]
struct TestBus {
    ticks_per_ms: u64,
    now: Cell<u64>,
    rx: RefCell<VecDeque<CanFrame>>,
    losses: Cell<usize>,
    received: Cell<usize>,
    refill: Cell<usize>,
    rx_tick_ms: Cell<u64>,
    fp_send_ms: Cell<u32>,
    submissions: RefCell<Vec<Submission>>,
    accepted: RefCell<Vec<Submission>>,
}

impl TestBus {
    fn enqueue(&self, frame: CanFrame) {
        let mut rx = self.rx.borrow_mut();
        if rx.len() == RX_CAP {
            self.losses.set(self.losses.get() + 1);
        } else {
            rx.push_back(frame);
        }
    }

    fn record(&self, frame: CanFrame) -> Submission {
        Submission {
            frame,
            at: self.now.get(),
            after_rx: self.received.get(),
        }
    }

    fn fragments(&self) -> Vec<Submission> {
        self.submissions
            .borrow()
            .iter()
            .copied()
            .filter(|tx| tx.frame.id.pgn() == FP_PGN)
            .collect()
    }
}

struct InMemoryBus<'a>(&'a TestBus);

impl CanBus for InMemoryBus<'_> {
    type Error = ();

    async fn send(&mut self, frame: &CanFrame) -> Result<(), Self::Error> {
        self.0.submissions.borrow_mut().push(self.0.record(*frame));
        if frame.id.pgn() == FP_PGN {
            ManualClock(&self.0.now, self.0.ticks_per_ms)
                .delay_ms(self.0.fp_send_ms.get())
                .await;
        }
        self.0.accepted.borrow_mut().push(self.0.record(*frame));
        Ok(())
    }

    async fn recv(&mut self) -> Result<CanFrame, Self::Error> {
        poll_fn(|_| {
            let frame = self.0.rx.borrow_mut().pop_front();
            let Some(frame) = frame else {
                return Poll::Pending;
            };
            self.0.received.set(self.0.received.get() + 1);
            self.0.now.set(self.0.now.get() + self.0.rx_tick_ms.get());
            // A finite burst keeps the FIFO continuously readable, including
            // past the budget, without requiring tasks or real time.
            if self.0.refill.get() > 0 {
                self.0.refill.set(self.0.refill.get() - 1);
                self.0.enqueue(data_frame(50));
            }
            Poll::Ready(Ok(frame))
        })
        .await
    }
}

struct Rig<'a> {
    bus: &'a TestBus,
    step: &'a mut dyn FnMut(),
    try_queue: &'a dyn Fn(usize, SupervisorCommand) -> bool,
    address: &'a dyn Fn(usize) -> Option<u8>,
}

impl Rig<'_> {
    fn at(&mut self, now: u64) {
        assert!(now >= self.bus.now.get());
        self.bus.now.set(now);
        (self.step)();
    }

    fn settle(&mut self) {
        let scale = self.bus.ticks_per_ms;
        self.at(0);
        self.at(153 * scale);
        self.at(READY_MS * scale);
        assert_eq!(
            ((self.address)(0), (self.address)(1)),
            (Some(FIRST), Some(SECOND))
        );
    }

    fn settle_first_controller(&mut self) -> (usize, u64) {
        let times = [(NAME, FIRST), (IsoName::from_raw(2), SECOND)].map(|(name, preferred)| {
            AddressClaimEngine::new(name, AddressClaimStrategy::Fixed { preferred })
                .unwrap()
                .poll(0, None)
                .wake_at_ms
                .unwrap()
        });
        let first = usize::from(times[1] < times[0]);
        let second = 1 - first;
        let scale = self.bus.ticks_per_ms;
        for at in [
            0,
            times[first],
            times[second],
            times[first] + u64::from(CLAIM_DELAY_MS),
        ] {
            self.at(at * scale);
        }
        assert_eq!((self.address)(first), Some([FIRST, SECOND][first]));
        assert_eq!((self.address)(second), None);
        (first, (times[second] + u64::from(CLAIM_DELAY_MS)) * scale)
    }

    fn queue(&self, index: usize, cmd: SupervisorCommand) {
        assert!((self.try_queue)(index, cmd));
    }

    fn start_fast_packet(&mut self) {
        self.queue(0, fast_packet());
        (self.step)();
        assert_eq!(self.bus.fragments().len(), 1);
    }
}

fn with_runner(test: impl FnOnce(&mut Rig<'_>)) {
    with_timed_runner(1, test);
}

fn with_timed_runner(ticks_per_ms: u64, test: impl FnOnce(&mut Rig<'_>)) {
    let bus = TestBus {
        ticks_per_ms,
        ..TestBus::default()
    };
    let manager = AddressManager::with_controllers(
        InMemoryBus(&bus),
        ManualClock(&bus.now, ticks_per_ms),
        [
            (NAME, AddressClaimStrategy::Fixed { preferred: FIRST }),
            (
                IsoName::from_raw(2),
                AddressClaimStrategy::Fixed { preferred: SECOND },
            ),
        ],
    )
    .unwrap();
    #[cfg(feature = "embassy")]
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
    #[cfg(feature = "embassy")]
    use korri_n2k::protocol::management::address_supervisor::ClaimedAddress;
    #[cfg(feature = "embassy")]
    let commands = [const { Channel::<CriticalSectionRawMutex, _, 1>::new() }; 2];
    #[cfg(feature = "embassy")]
    let claimed = [const { ClaimedAddress::new() }; 2];
    #[cfg(feature = "embassy")]
    let parts = AddressService::<_, _, 1, 0, 2>::with_controllers(
        manager,
        [Some(&commands[0]), Some(&commands[1])],
        None,
        [&claimed[0], &claimed[1]],
    )
    .into_multi_parts();
    #[cfg(feature = "tokio")]
    let parts = AddressService::new(manager, 1, 0).into_multi_parts();
    let handles = parts.handles.map(Option::unwrap);
    let mut runner = pin!(parts.runner.drive());
    test(&mut Rig {
        bus: &bus,
        step: &mut || {
            assert!(runner
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending())
        },
        try_queue: &|index, cmd| {
            let mut request = pin!(handles[index].send_command(cmd));
            match request
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
            {
                Poll::Pending => false,
                #[cfg(feature = "embassy")]
                Poll::Ready(()) => true,
                #[cfg(feature = "tokio")]
                Poll::Ready(result) => {
                    result.unwrap();
                    true
                }
            }
        },
        address: &|index| handles[index].claimed_address(),
    });
    assert_eq!(bus.losses.get(), 0, "mock RX FIFO overflowed");
}

#[test]
fn a_lost_address_stops_a_fast_packet_send() {
    with_runner(|rig| {
        rig.settle();
        rig.start_fast_packet();
        for elapsed in [2, 4, 6, 8] {
            rig.at(READY_MS + elapsed);
        }
        assert_eq!(rig.bus.fragments().len(), 5);

        rig.bus.enqueue(lower_claim(FIRST));
        rig.at(READY_MS + 10);
        assert_eq!(
            (rig.address)(0),
            None,
            "claim must be processed during the Fast Packet"
        );
        assert_eq!(
            rig.bus.fragments().len(),
            5,
            "due fragment must not beat the conflict"
        );

        // Fixed strategy retries after Cannot Claim and regains the very same SA.
        rig.at(READY_MS + 10 + 153);
        let retry = rig.bus.now.get() + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS);
        rig.at(retry);
        rig.at(retry + u64::from(CLAIM_DELAY_MS));
        assert_eq!((rig.address)(0), Some(FIRST));
        rig.at(retry + u64::from(CLAIM_DELAY_MS) + 60);
        assert_eq!(
            rig.bus.fragments().len(),
            5,
            "discarded fragments must not resume"
        );
    });
}

#[test]
fn fast_packet_send_in_progress_finishes_before_processing_loss() {
    with_runner(|rig| {
        rig.settle();
        rig.bus.fp_send_ms.set(3);
        rig.start_fast_packet();
        rig.bus.enqueue(lower_claim(FIRST));
        rig.at(READY_MS + 1);
        assert_eq!((rig.address)(0), Some(FIRST));
        assert!(rig
            .bus
            .accepted
            .borrow()
            .iter()
            .all(|tx| tx.frame.id.pgn() != FP_PGN));
        rig.at(READY_MS + 3);
        assert_eq!((rig.address)(0), None);
        assert_eq!(
            rig.bus.accepted.borrow().last().unwrap().frame.id.pgn(),
            FP_PGN
        );
        rig.at(READY_MS + 5);
        assert_eq!(rig.bus.fragments().len(), 1);
    });
}

#[test]
fn a_request_is_answered_between_fast_packet_fragments() {
    with_runner(|rig| {
        rig.settle();
        rig.start_fast_packet();
        rig.bus.enqueue(claim_request(FIRST));
        rig.at(READY_MS + 1);
        let response = rig.bus.submissions.borrow().last().unwrap().frame;
        assert_eq!(response, build_address_claim_frame(NAME, FIRST));
        assert_eq!((rig.address)(0), Some(FIRST));
        assert_eq!(rig.bus.fragments().len(), 1);
        rig.at(READY_MS + 3);
        assert_eq!(rig.bus.fragments().len(), 2, "RX must not restart the gap");
    });
}

#[test]
fn a_sibling_loss_does_not_stop_a_fast_packet_send() {
    with_runner(|rig| {
        rig.settle();
        rig.start_fast_packet();
        rig.bus.enqueue(lower_claim(SECOND));
        rig.at(READY_MS + 1);
        assert_eq!((rig.address)(1), None);
        assert_eq!((rig.address)(0), Some(FIRST));
        for i in 1..29 {
            rig.at(READY_MS + 1 + 2 * i);
        }
        assert_eq!(rig.bus.fragments().len(), 29);
    });
}

#[test]
fn fast_packet_runner_keeps_commands_and_due_fragments_moving_under_rx() {
    with_runner(|rig| {
        rig.settle();
        let second = data_frame(SECOND);
        rig.queue(1, SupervisorCommand::SendRawFrame(second));
        rig.bus.refill.set(23);
        rig.bus.enqueue(data_frame(50));
        (rig.step)();
        let command = *rig.bus.submissions.borrow().last().unwrap();
        assert_eq!(command.frame, second);
        assert!(
            (1..=8).contains(&command.after_rx),
            "command waited for {} RX",
            command.after_rx
        );

        rig.start_fast_packet();
        rig.queue(1, SupervisorCommand::SendRawFrame(second));
        rig.bus.rx_tick_ms.set(1);
        rig.bus.refill.set(23);
        rig.bus.enqueue(data_frame(50));
        rig.at(READY_MS + 2);
        let fragments = rig.bus.fragments();
        assert!(
            fragments.len() >= 3,
            "RX burst starved the active Fast Packet: {fragments:?}"
        );
        assert!((fragments[1].after_rx - fragments[0].after_rx) <= 8);
        assert!((fragments[2].after_rx - fragments[1].after_rx) <= 8);
        // Channel capacity one: another enqueue must stay pending while the FP owns TX.
        assert!(!(rig.try_queue)(1, SupervisorCommand::SendRawFrame(second)));
    });
}

#[test]
fn a_200_byte_fast_packet_keeps_framing_and_paces_from_send_acceptance() {
    with_runner(|rig| {
        rig.settle();
        rig.bus.fp_send_ms.set(3);
        rig.start_fast_packet();
        for i in 0..29 {
            rig.at(READY_MS + 5 * i + 3); // driver accepts this fragment
            rig.at(READY_MS + 5 * i + 4); // no new submission before acceptance + 2 ms
            assert_eq!(rig.bus.fragments().len(), (i + 1) as usize);
            if i < 28 {
                rig.at(READY_MS + 5 * (i + 1));
            }
        }
        let sent = rig.bus.fragments();
        let accepted = rig.bus.accepted.borrow();
        let accepted: Vec<_> = accepted
            .iter()
            .filter(|tx| tx.frame.id.pgn() == FP_PGN)
            .collect();
        assert_eq!(sent.len(), 29);
        assert_eq!(accepted.len(), 29);
        let sequence = sent[0].frame.data[0] >> 5;
        let id = CanId::builder(FP_PGN, FIRST)
            .to_destination(50)
            .with_priority(3)
            .build()
            .unwrap();
        let mut reassembled = Vec::new();
        for (i, tx) in sent.iter().enumerate() {
            assert_eq!(tx.frame.id, id);
            assert_eq!(tx.frame.len, 8);
            assert_eq!(tx.frame.data[0], (sequence << 5) | i as u8);
            if i == 0 {
                assert_eq!(usize::from(tx.frame.data[1]), PAYLOAD_LEN);
                reassembled.extend_from_slice(&tx.frame.data[2..]);
            } else {
                assert!(tx.at >= accepted[i - 1].at + 2);
                reassembled.extend_from_slice(&tx.frame.data[1..]);
            }
        }
        assert_eq!(&reassembled[..PAYLOAD_LEN], &payload()[..PAYLOAD_LEN]);
        assert_eq!(&reassembled[PAYLOAD_LEN..], &[0xFF; 2]);
    });
}

#[test]
fn submillisecond_acceptance_preserves_two_ms_on_the_reference_timer() {
    with_timed_runner(1_000, |rig| {
        rig.settle();
        let origin = 1_000 * READY_MS;
        rig.at(origin + 900);
        rig.start_fast_packet();
        rig.bus.enqueue(data_frame(50));
        rig.at(origin + 1_100);
        rig.at(origin + 2_100);
        rig.at(origin + 2_899);
        let early = rig.bus.fragments();
        assert!(
            early.len() == 1,
            "gap after acceptance was {} us",
            early[1].at - early[0].at
        );
        rig.at(origin + 3_100);
        let submissions = rig.bus.fragments();
        let accepted = rig.bus.accepted.borrow();
        let first = accepted
            .iter()
            .find(|tx| tx.frame.id.pgn() == FP_PGN)
            .unwrap();
        assert_eq!(submissions.len(), 2);
        let gap = submissions[1].at - first.at;
        assert!(gap >= 2_000, "gap after acceptance was {gap} us");
    });
}

#[test]
fn an_already_consumed_receive_quota_applies_when_the_fragment_becomes_due() {
    with_runner(|rig| {
        rig.settle();
        rig.start_fast_packet();
        rig.bus.refill.set(7);
        rig.bus.enqueue(data_frame(50));
        rig.at(READY_MS + 1);
        assert_eq!(rig.bus.received.get(), 8);
        assert_eq!(rig.bus.fragments().len(), 1);
        rig.at(READY_MS + 2);
        assert_eq!(rig.bus.fragments().len(), 1);
        rig.bus.enqueue(data_frame(50));
        rig.at(READY_MS + 3);
        let submissions = rig.bus.fragments();
        assert_eq!(submissions.len(), 2);
        assert_eq!(submissions[1].after_rx, 8, "the quota was already spent");
        assert_eq!(
            rig.bus.received.get(),
            9,
            "the deferred frame must not be lost"
        );
    });
}

#[test]
fn rx_waking_the_runner_at_the_rounded_target_is_processed_after_the_due_fragment() {
    with_timed_runner(1_000, |rig| {
        rig.settle();
        let origin = 1_000 * READY_MS;
        rig.at(origin + 900);
        rig.start_fast_packet();
        rig.bus.refill.set(7);
        rig.bus.enqueue(data_frame(50));
        rig.at(origin + 1_100);
        assert_eq!(rig.bus.received.get(), 8);
        let before = rig.bus.submissions.borrow().len();

        // The rounded target has arrived but the relative timer wakes at +3100 µs.
        rig.bus.enqueue(claim_request(FIRST));
        rig.at(origin + 3_000);
        let sent = rig.bus.submissions.borrow();
        let [fragment, response] = &sent[before..] else {
            panic!(
                "expected a fragment followed by a response: {:?}",
                &sent[before..]
            );
        };
        assert_eq!(fragment.frame.id.pgn(), FP_PGN);
        assert_eq!(response.frame, build_address_claim_frame(NAME, FIRST));
    });
}

#[test]
fn a_conflict_at_the_claim_deadline_beats_a_due_fragment_even_after_the_quota() {
    with_runner(|rig| {
        let (first, deadline) = rig.settle_first_controller();
        let second = 1 - first;
        let [first_address, second_address] = [[FIRST, SECOND], [SECOND, FIRST]][first];
        rig.at(deadline - 3);
        rig.queue(first, fast_packet());
        (rig.step)();
        rig.bus.refill.set(7);
        rig.bus.enqueue(data_frame(50));
        rig.at(deadline - 1);
        assert_eq!(rig.bus.received.get(), 8);
        rig.bus.enqueue(lower_claim(second_address));
        rig.at(deadline);
        assert_eq!((rig.address)(second), None);
        assert_eq!((rig.address)(first), Some(first_address));
        let emissions = rig.bus.fragments();
        assert_eq!(emissions.len(), 2);
        assert_eq!(emissions[1].after_rx, 9);
        assert_eq!(emissions[1].frame.id.source_address(), first_address);
    });
}

#[test]
fn a_whole_relative_gap_does_not_need_an_extra_tick() {
    with_timed_runner(1_000, |rig| {
        rig.settle();
        let origin = 1_000 * READY_MS;
        rig.at(origin + 900);
        rig.start_fast_packet();
        rig.at(origin + 2_899);
        assert_eq!(rig.bus.fragments().len(), 1);
        rig.at(origin + 2_900);
        assert_eq!(rig.bus.fragments().len(), 2);
    });
}

#[test]
fn repeated_receives_do_not_move_the_rounded_target() {
    with_timed_runner(1_000, |rig| {
        rig.settle();
        let origin = 1_000 * READY_MS;
        rig.at(origin + 900);
        rig.start_fast_packet();
        for time in [950, 1_100, 1_800, 2_100, 2_800, 2_999] {
            rig.bus.enqueue(data_frame(50));
            rig.at(origin + time);
            assert_eq!(rig.bus.fragments().len(), 1);
        }
        rig.bus.enqueue(data_frame(50));
        rig.at(origin + 3_000);
        assert_eq!(rig.bus.received.get(), 7);
        assert_eq!(rig.bus.fragments().len(), 2);
    });
}

#[test]
fn a_claim_deadline_before_the_first_gap_poll_preserves_reference_timer_pacing() {
    with_timed_runner(1_000, |rig| {
        let (first, deadline) = rig.settle_first_controller();
        rig.bus.fp_send_ms.set(1);
        rig.at(deadline - 100);
        rig.queue(first, fast_packet());
        (rig.step)();
        rig.at(deadline + 900); // success, with the claim deadline already due
        assert_eq!((rig.address)(1 - first), Some([FIRST, SECOND][1 - first]));
        rig.at(deadline + 2_899);
        assert_eq!(rig.bus.fragments().len(), 1);
        rig.at(deadline + 3_000);
        assert_eq!(rig.bus.fragments().len(), 2);
    });
}
