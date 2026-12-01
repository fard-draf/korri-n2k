//! Opt-in BAM RX through the real Embassy runner on the isolated STM32G431 bench.
#![no_std]
#![no_main]

#[path = "../../../commanded_address_fixtures.rs"]
mod fixtures;

use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use fixtures::*;
use korri_hil_firmware::{
    conf::*,
    exit,
    ports::{Stm32CanBus, Stm32Timer},
    starter,
};
use korri_n2k::protocol::{
    management::{
        address_claiming::{
            AddressClaimStrategy,
            engine::{ClaimEvent, ClaimStatus},
        },
        address_manager::AddressManager,
        address_supervisor::{AddressFrames, AddressRunner, AddressService, ClaimedAddress},
        iso_name::IsoName,
    },
    transport::can_frame::CanFrame,
};

const RX_CAPACITY: usize = 8;
static FRAMES: Channel<CriticalSectionRawMutex, CanFrame, RX_CAPACITY> = Channel::new();
static CLAIMED: ClaimedAddress = ClaimedAddress::new();
static EVENTS: Channel<CriticalSectionRawMutex, (u8, u64), 1> = Channel::new();

type Runner = AddressRunner<
    'static,
    Stm32CanBus<'static, CAN_TX_BUF_DEPTH, CAN_RX_BUF_DEPTH>,
    Stm32Timer,
    0,
    RX_CAPACITY,
>;

#[embassy_executor::task]
async fn run(runner: Runner) {
    let result = runner
        .drive_with_claim_events(|index, event| {
            let at_ms = Instant::now().as_millis();
            let ClaimEvent::CommandedAddressAcquired(address) = event else {
                panic!("unexpected NAME conflict");
            };
            assert_eq!(index, 0);
            assert_eq!(CLAIMED.status(), Some(ClaimStatus::Claimed(address)));
            EVENTS
                .try_send((address, at_ms))
                .expect("extra claim event");
        })
        .await;
    defmt::error!("address runner stopped: {}", defmt::Debug2Format(&result));
    exit(false)
}

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let can = starter::init_can(starter::init_bsp());
    let manager = AddressManager::new(
        Stm32CanBus::new(can),
        Stm32Timer,
        IsoName::from_raw(u64::from_le_bytes(DUT_NAME)),
        AddressClaimStrategy::SelfConfigurable {
            addresses: &[PREFERRED, LOST],
        },
    )
    .expect("NAME and strategy agree")
    .with_commanded_address_rx();
    let parts = AddressService::<_, _, 0, RX_CAPACITY>::new(manager, None, Some(&FRAMES), &CLAIMED)
        .into_parts();
    spawner.spawn(run(parts.runner)).expect("spawn runner");
    let result = with_timeout(
        Duration::from_secs(20),
        check(parts.frames.expect("frame channel given")),
    )
    .await;
    if result.is_err() {
        defmt::error!("Commanded Address RX deadline");
    }
    exit(result.is_ok());
}

async fn check(mut frames: AddressFrames<'static, RX_CAPACITY>) {
    use ClaimStatus::{CannotClaim, Claimed, Claiming};

    wait_held(PREFERRED).await;
    defmt::info!("Commanded Address RX: initial claim acquired");
    let started = receive(
        &mut frames,
        &ACQUIRE,
        Claimed(PREFERRED),
        Claiming(ACQUIRED),
    )
    .await;
    receive(&mut frames, &IGNORE, Claiming(ACQUIRED), Claiming(ACQUIRED)).await;
    confirm(ACQUIRED, started).await;
    held_without_events(ACQUIRED).await;
    defmt::info!("Commanded Address RX: confirmed on time, no replay");

    receive(&mut frames, &LOSE, Claimed(ACQUIRED), Claiming(LOST)).await;
    receive(
        &mut frames,
        &RIVAL_AT_LOST,
        Claiming(LOST),
        Claiming(PREFERRED),
    )
    .await;
    wait_held(PREFERRED).await;
    defmt::info!("Commanded Address RX: fallback acquired without event");
    // The failed commanded address is in the strategy, but must be skipped.
    receive(
        &mut frames,
        &RIVAL_AT_PREFERRED,
        Claimed(PREFERRED),
        CannotClaim,
    )
    .await;
    defmt::info!("Commanded Address RX: CannotClaim");

    let started = receive(&mut frames, &RECOVER, CannotClaim, Claiming(RECOVERED)).await;
    confirm(RECOVERED, started).await;
    held_without_events(RECOVERED).await;
    defmt::info!("Commanded Address RX: confirmed after CannotClaim");
}

/// The runner forwards these frames after processing them, even if it did not
/// accept a complete command. Check receipt and the published engine state.
async fn receive(
    frames: &mut AddressFrames<'static, RX_CAPACITY>,
    fixture: &[WireFrame],
    before_completion: ClaimStatus,
    after_completion: ClaimStatus,
) -> u64 {
    for (i, &(id, data)) in fixture.iter().enumerate() {
        let frame = loop {
            let rx = frames.recv().await;
            if [
                ACQUIRE[0].0,
                ACQUIRE[1].0,
                RIVAL_AT_LOST[0].0,
                RIVAL_AT_PREFERRED[0].0,
            ]
            .contains(&rx.id.0)
            {
                break rx;
            }
        };
        assert_eq!((frame.id.0, frame.len, frame.data), (id, 8, data));
        let expected = if i + 1 == fixture.len() {
            after_completion
        } else {
            before_completion
        };
        assert_eq!(CLAIMED.status(), Some(expected));
        assert!(
            EVENTS.try_receive().is_err(),
            "unexpected claim event on fixture receipt"
        );
    }
    Instant::now().as_millis()
}

async fn confirm(address: u8, started_ms: u64) {
    let (actual, at_ms) = EVENTS.receive().await;
    assert_eq!(actual, address);
    // Receipt of the last TP.DT and submission of the claim share the runner turn.
    // Allow millis rounding and scheduling, not a fresh 250 ms wait after IGNORE.
    let elapsed = at_ms - started_ms;
    assert!(
        (248..=260).contains(&elapsed),
        "confirmation after {elapsed} ms"
    );
    assert_eq!(CLAIMED.status(), Some(ClaimStatus::Claimed(address)));
}

async fn wait_held(address: u8) {
    while CLAIMED.status() != Some(ClaimStatus::Claimed(address)) {
        assert!(
            EVENTS.try_receive().is_err(),
            "unexpected claim event while waiting"
        );
        Timer::after_millis(1).await;
    }
    assert!(
        EVENTS.try_receive().is_err(),
        "unexpected claim event on acquisition"
    );
}

async fn held_without_events(address: u8) {
    let until = Instant::now() + Duration::from_millis(300);
    loop {
        assert_eq!(CLAIMED.status(), Some(ClaimStatus::Claimed(address)));
        assert!(
            EVENTS.try_receive().is_err(),
            "unexpected event after confirmation"
        );
        if Instant::now() >= until {
            break;
        }
        Timer::after_millis(1).await;
    }
}
