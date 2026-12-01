//! Same offline receive scenario driven by the selected runtime's real runner.
mod helpers {
    include!("../../helpers/mod.rs");
}

use helpers::{MockCanBus, MockTimer};
use korri_n2k::protocol::{
    constants::iso_delay::CLAIM_DELAY_MS,
    management::{
        address_claiming::{
            build_address_claim_frame,
            engine::{ClaimEvent, ClaimStatus},
            AddressClaimStrategy,
        },
        address_manager::AddressManager,
        address_supervisor::AddressService,
        iso_name::IsoName,
    },
    transport::{can_frame::CanFrame, can_id::CanId, traits::can_bus::CanBus},
};
use tokio::time::{sleep, timeout, Duration};

const NAME: IsoName = IsoName::from_raw(0x1234_5678_90AB_CDEF);

fn commanded_address_bam(address: u8) -> [CanFrame; 3] {
    // Fixed wire fixture; no transmit API or physical driver involved.
    [
        (0x1CEC_FF10, [0x20, 9, 0, 2, 0xFF, 0xD8, 0xFE, 0]),
        (0x1CEB_FF10, [1, 0xEF, 0xCD, 0xAB, 0x90, 0x78, 0x56, 0x34]),
        (
            0x1CEB_FF10,
            [2, 0x12, address, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ),
    ]
    .map(|(id, data)| CanFrame {
        id: CanId(id),
        data,
        len: 8,
    })
}

async fn receive_command_on_test_bus(host: &mut MockCanBus, address: u8) {
    for frame in commanded_address_bam(address) {
        host.send(&frame).await.unwrap();
        sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn commanded_address_runner_publishes_confirmation_and_conflict_separately() {
    let (dut, mut host) = MockCanBus::create_pair();
    let manager = AddressManager::new(
        dut,
        MockTimer::new(),
        NAME,
        AddressClaimStrategy::Fixed { preferred: 42 },
    )
    .unwrap()
    .with_commanded_address_rx();
    #[cfg(feature = "embassy")]
    let parts = {
        use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
        use korri_n2k::protocol::management::address_supervisor::{
            ClaimedAddress, SupervisorCommand,
        };
        static COMMANDS: Channel<CriticalSectionRawMutex, SupervisorCommand, 1> = Channel::new();
        static CLAIMED: ClaimedAddress = ClaimedAddress::new();
        AddressService::<_, _, 1, 0>::new(manager, Some(&COMMANDS), None, &CLAIMED).into_parts()
    };
    #[cfg(feature = "tokio")]
    let parts = AddressService::new(manager, 1, 0).into_parts();
    let handle = parts.handle.unwrap();
    let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();
    let runner = parts.runner.drive_with_claim_events(move |index, event| {
        events_tx.send((index, event)).unwrap();
    });
    let settle = Duration::from_millis(u64::from(CLAIM_DELAY_MS) + 1);
    tokio::pin!(runner);

    tokio::select! {
        result = &mut runner => panic!("runner stopped unexpectedly: {result:?}"),
        result = timeout(Duration::from_secs(3), async {
            assert_eq!(host.recv().await.unwrap(), build_address_claim_frame(NAME, 42));
            sleep(settle).await;
            assert_eq!(handle.claim_status(), Some(ClaimStatus::Claimed(42)));

            receive_command_on_test_bus(&mut host, 80).await;
            let claim = build_address_claim_frame(NAME, 80);
            assert_eq!(host.recv().await.unwrap(), claim);
            assert_eq!(handle.claim_status(), Some(ClaimStatus::Claiming(80)));
            assert!(events_rx.try_recv().is_err());
            assert_eq!(events_rx.recv().await, Some((0, ClaimEvent::CommandedAddressAcquired(80))));
            assert_eq!(handle.claimed_address(), Some(80));

            host.send(&claim).await.unwrap();
            assert_eq!(events_rx.recv().await, Some((0, ClaimEvent::NameConflict)));
            assert_eq!(host.recv().await.unwrap(), claim);
            assert_eq!(handle.claim_status(), Some(ClaimStatus::Claimed(80)));

            receive_command_on_test_bus(&mut host, 81).await;
            let attempt = build_address_claim_frame(NAME, 81);
            assert_eq!(host.recv().await.unwrap(), attempt);
            host.send(&attempt).await.unwrap();
            assert_eq!(events_rx.recv().await, Some((0, ClaimEvent::NameConflict)));
            assert_eq!(handle.claim_status(), Some(ClaimStatus::NameConflict));
            assert_eq!(handle.claimed_address(), None);

            receive_command_on_test_bus(&mut host, 82).await;
            sleep(settle).await;
            assert!(host.try_recv().is_none());
            assert!(events_rx.try_recv().is_err());
        }) => result.expect("offline scenario timed out"),
    }
}

#[tokio::test]
async fn winning_sibling_loopback_prevents_commanded_address_acquisition() {
    use core::{
        cell::Cell,
        future::{poll_fn, Future},
        task::{Context, Poll, Waker},
    };
    use korri_n2k::protocol::{
        constants::iso_delay::CANNOT_CLAIM_RETRY_DELAY_MS,
        transport::traits::korri_timer::{Clock, KorriTimer},
    };

    struct ManualTimer<'a>(&'a Cell<u64>);
    impl Clock for ManualTimer<'_> {
        fn now_ms(&self) -> u64 {
            self.0.get()
        }
    }
    impl KorriTimer for ManualTimer<'_> {
        async fn delay_ms(&mut self, millis: u32) {
            let deadline = self.now_ms() + u64::from(millis);
            poll_fn(|_| {
                if self.now_ms() >= deadline {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
        }
    }

    struct SteppedBus(MockCanBus);
    impl CanBus for SteppedBus {
        type Error = ();

        async fn send(&mut self, frame: &CanFrame) -> Result<(), Self::Error> {
            // Stop before each emission so the test observes any status it published.
            tokio::task::yield_now().await;
            self.0.send(frame).await
        }

        async fn recv(&mut self) -> Result<CanFrame, Self::Error> {
            self.0.recv().await
        }
    }

    let winner = IsoName::from_raw(2);
    let requester = IsoName::from_raw(3);
    let (dut, mut host) = MockCanBus::create_pair();
    let now = Cell::new(0);
    let manager = AddressManager::with_controllers(
        SteppedBus(dut),
        ManualTimer(&now),
        [
            (NAME, AddressClaimStrategy::Fixed { preferred: 42 }),
            (winner, AddressClaimStrategy::Fixed { preferred: 80 }),
            (requester, AddressClaimStrategy::Fixed { preferred: 43 }),
        ],
    )
    .unwrap()
    .with_commanded_address_rx();
    #[cfg(feature = "embassy")]
    let parts = {
        use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
        use korri_n2k::protocol::management::address_supervisor::{
            ClaimedAddress, SupervisorCommand,
        };
        static COMMANDS: Channel<CriticalSectionRawMutex, SupervisorCommand, 1> = Channel::new();
        static CLAIMED: [ClaimedAddress; 3] = [const { ClaimedAddress::new() }; 3];
        static TARGET_COMMANDS: Channel<CriticalSectionRawMutex, SupervisorCommand, 1> =
            Channel::new();
        AddressService::<_, _, 1, 0, 3>::with_controllers(
            manager,
            [Some(&TARGET_COMMANDS), None, Some(&COMMANDS)],
            None,
            [&CLAIMED[0], &CLAIMED[1], &CLAIMED[2]],
        )
        .into_multi_parts()
    };
    #[cfg(feature = "tokio")]
    let parts = AddressService::new(manager, 1, 0).into_multi_parts();
    let [Some(target), _, Some(requesting)] = parts.handles else {
        panic!("command channels requested");
    };
    let mut events = Vec::new();
    let observed = {
        let mut runner = core::pin::pin!(parts
            .runner
            .drive_with_claim_events(|i, e| events.push((i, e))));
        let mut observed = Vec::new();
        let mut step = || {
            assert!(runner
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            observed.push(target.claim_status());
        };

        step(); // schedule the initial claims
        now.set(153); // all initial send deadlines have passed
        step(); // enter the first send
        for (name, address) in [(NAME, 42), (winner, 80), (requester, 43)] {
            step();
            assert_eq!(
                host.try_recv(),
                Some(build_address_claim_frame(name, address))
            );
        }

        // The stronger external claimant goes away; the sister retries 80 later.
        now.set(now.get() + 1);
        host.send(&build_address_claim_frame(IsoName::from_raw(1), 80))
            .await
            .unwrap();
        step(); // schedule Cannot Claim
        now.set(now.get() + 153);
        step(); // enter the send
        step();
        assert_eq!(
            host.try_recv(),
            Some(build_address_claim_frame(winner, 254))
        );

        let retry = now.get() + u64::from(CANNOT_CLAIM_RETRY_DELAY_MS);
        let deadline = retry + 1;
        now.set(deadline - u64::from(CLAIM_DELAY_MS));
        step(); // settle 42 and 43 before the command
        assert_eq!(target.claimed_address(), Some(42));
        for frame in commanded_address_bam(80) {
            host.send(&frame).await.unwrap();
        }
        step();
        step();
        let commanded = build_address_claim_frame(NAME, 80);
        assert_eq!(host.try_recv(), Some(commanded));
        assert_eq!(target.claim_status(), Some(ClaimStatus::Claiming(80)));

        let request = CanFrame {
            id: CanId(0x18EA_FF2B), // Global ISO Request from 43 for PGN 60928.
            data: [0x00, 0xEE, 0, 0, 0, 0, 0, 0],
            len: 3,
        };
        now.set(retry - 1);
        #[cfg(feature = "tokio")]
        requesting.send_raw_frame(&request).await.unwrap();
        #[cfg(feature = "embassy")]
        requesting.send_raw_frame(&request).await;
        step(); // begin sending the request before the retry is due
        now.set(retry);
        step(); // deliver the local request with the retry due
        assert_eq!(host.try_recv(), Some(request));
        step();
        assert_eq!(host.try_recv(), Some(commanded));
        step();
        let winning = build_address_claim_frame(winner, 80);
        assert_eq!(host.try_recv(), Some(winning));

        // The winning sibling sent and acknowledged its claim before the deadline.
        // The requester's own answer holds up the loopback pass until the deadline.
        now.set(deadline);
        step();
        assert_eq!(
            host.try_recv(),
            Some(build_address_claim_frame(requester, 43))
        );
        for _ in 0..8 {
            step();
        }
        let sent: Vec<_> = core::iter::from_fn(|| host.try_recv()).collect();
        assert!(
            sent.contains(&build_address_claim_frame(NAME, 42)),
            "no fallback: {sent:?}"
        );
        assert_eq!(target.claim_status(), Some(ClaimStatus::Claiming(42)));
        now.set(deadline + u64::from(CLAIM_DELAY_MS));
        step();
        assert_eq!(target.claim_status(), Some(ClaimStatus::Claimed(42)));
        observed
    };
    assert!(
        !observed.contains(&Some(ClaimStatus::Claimed(80))) && events.is_empty(),
        "must never publish the losing address; observed {observed:?}, events {events:?}"
    );
}
