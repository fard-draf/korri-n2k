//! Discovery behind the runner, on both runtimes and a paused clock: the claim
//! engine arbitrates every claim the discovery loop reads.
mod helpers {
    include!("../../helpers/mod.rs");
}

use core::{future::Future, pin::pin};
use futures_util::future::{select, Either, FutureExt};
use helpers::{MockCanBus, MockTimer};
use korri_n2k::protocol::{
    management::{
        address_claiming::{build_address_claim_frame, AddressClaimStrategy},
        address_manager::AddressManager,
        address_supervisor::{AddressFrames, AddressHandle, AddressService},
        iso_name::IsoName,
        network_discovering::engine::{AddressRequester, RequestAction},
    },
    transport::{
        can_frame::CanFrame,
        can_id::CanId,
        traits::{
            can_bus::CanBus,
            korri_timer::{Clock, KorriTimer},
        },
    },
};
use tokio::time::{sleep, timeout, Duration, Instant};

const MY_NAME: IsoName = IsoName::from_raw(200);
const MY_ADDRESS: u8 = 17;
const LOWER_NAME: u64 = 100;
const HIGHER_NAME: u64 = 300;
const REQUEST: u32 = 59904;
const CLAIM: u32 = 60928;
const CMD_CAP: usize = 4;
const FRAME_CAP: usize = 8;

#[cfg(feature = "embassy")]
type Handle<'a> = AddressHandle<'a, CMD_CAP>;
#[cfg(feature = "embassy")]
type Frames<'a> = AddressFrames<'a, FRAME_CAP>;
#[cfg(feature = "tokio")]
type Handle<'a> = AddressHandle;
#[cfg(feature = "tokio")]
type Frames<'a> = AddressFrames;

async fn recv(frames: &mut Frames<'_>) -> Option<CanFrame> {
    #[cfg(feature = "embassy")]
    return Some(frames.recv().await);
    #[cfg(feature = "tokio")]
    return frames.recv().await;
}

/// The loop documented in `network_discovering`; keep the two identical.
async fn discover(
    handle: &Handle<'_>,
    frames: &mut Frames<'_>,
    timer: &mut MockTimer,
    devices: &mut [(u8, IsoName)],
    mut on_frame: impl FnMut(CanFrame),
) -> Option<usize> {
    let source = handle.claimed_address()?;
    while let Some(Some(frame)) = recv(frames).now_or_never() {
        on_frame(frame);
    }

    let mut requester = AddressRequester::new(source, devices);
    let Ok(RequestAction::Send(request)) = requester.poll(timer.now_ms(), None) else {
        return None;
    };
    #[cfg(feature = "embassy")]
    handle.send_raw_frame(&request).await;
    #[cfg(feature = "tokio")]
    handle.send_raw_frame(&request).await.ok()?;
    requester.tx_sent(timer.now_ms());

    let mut rx = Some(build_address_claim_frame(MY_NAME, source));
    loop {
        match requester.poll(timer.now_ms(), rx.as_ref()).ok()? {
            RequestAction::Wait(ms) => {
                rx = match select(pin!(recv(frames)), pin!(timer.delay_ms(ms))).await {
                    Either::Left((frame, _)) => {
                        on_frame(frame?);
                        frame
                    }
                    Either::Right(_) => None,
                };
            }
            RequestAction::Done(count) => {
                return (handle.claimed_address() == Some(source)).then_some(count);
            }
            RequestAction::Send(_) => return None,
        }
    }
}

struct Node<H, F> {
    handle: H,
    frames: F,
    timer: MockTimer,
    host: MockCanBus,
    devices: [(u8, IsoName); 8],
    /// What the loop gave back to the application.
    seen: Vec<CanFrame>,
}

impl Node<Handle<'_>, Frames<'_>> {
    async fn discover(&mut self) -> Option<usize> {
        discover(
            &self.handle,
            &mut self.frames,
            &mut self.timer,
            &mut self.devices,
            |frame| self.seen.push(frame),
        )
        .await
    }

    fn catalogue(&mut self, count: usize) -> Vec<(u8, u64)> {
        let mut found = self.devices[..count]
            .iter()
            .map(|&(address, name)| (address, name.raw()))
            .collect::<Vec<_>>();
        found.sort_unstable();
        found
    }
}

/// Run `test` on a node holding `MY_ADDRESS`, next to its runner. The runner
/// stops when `stop` resolves; `test` then goes on alone.
async fn with_node(
    stop: impl Future<Output = ()>,
    test: impl AsyncFnOnce(Node<Handle<'_>, Frames<'_>>),
) {
    let (dut, host) = MockCanBus::create_pair();
    let strategy = AddressClaimStrategy::Fixed {
        preferred: MY_ADDRESS,
    };
    let manager = AddressManager::new(dut, MockTimer::new(), MY_NAME, strategy).unwrap();

    #[cfg(feature = "embassy")]
    let (commands, received, claimed) = (
        embassy_sync::channel::Channel::new(),
        embassy_sync::channel::Channel::new(),
        korri_n2k::protocol::management::address_supervisor::ClaimedAddress::new(),
    );
    #[cfg(feature = "embassy")]
    let parts = AddressService::<_, _, CMD_CAP, FRAME_CAP>::new(
        manager,
        Some(&commands),
        Some(&received),
        &claimed,
    )
    .into_parts();
    #[cfg(feature = "tokio")]
    let parts = AddressService::new(manager, CMD_CAP, FRAME_CAP).into_parts();

    let mut node = Node {
        handle: parts.handle.unwrap(),
        frames: parts.frames.unwrap(),
        timer: MockTimer::new(),
        host,
        devices: [(0, IsoName::from_raw(0)); 8],
        seen: Vec::new(),
    };
    let runner = parts.runner;
    let run = async move {
        tokio::select! {
            result = runner.drive() => panic!("runner stopped: {result:?}"),
            _ = stop => {}
        }
    };
    let test = async {
        while node.handle.claimed_address().is_none() {
            sleep(Duration::from_millis(1)).await;
        }
        while node.host.try_recv().is_some() {}
        test(node).await;
    };
    let run = async {
        run.await;
        core::future::pending::<()>().await
    };
    tokio::select! {
        _ = run => {}
        _ = test => {}
    }
}

fn claim(address: u8, name: u64) -> CanFrame {
    build_address_claim_frame(IsoName::from_raw(name), address)
}

fn data_frame() -> CanFrame {
    CanFrame {
        id: CanId::builder(129025, 99).build().unwrap(),
        data: [7; 8],
        len: 8,
    }
}

/// Next frame the node puts on the bus, as `(PGN, source)`.
async fn next_sent(host: &mut MockCanBus) -> (u32, u8) {
    let frame = timeout(Duration::from_secs(1), host.recv())
        .await
        .expect("the node stayed silent")
        .unwrap();
    (frame.id.pgn(), frame.id.source_address())
}

#[tokio::test(start_paused = true)]
async fn discovery_behind_the_runner_lists_peers_and_returns_application_frames() {
    with_node(core::future::pending(), async |mut node| {
        // Queued before the request: not an answer to it, but still application traffic.
        node.host.send(&claim(66, 6)).await.unwrap();
        sleep(Duration::from_millis(1)).await;

        let mut host = node.host.clone();
        let (count, ()) = tokio::join!(node.discover(), async {
            assert_eq!(next_sent(&mut host).await, (REQUEST, MY_ADDRESS));
            for frame in [claim(42, 1), claim(43, 2), data_frame(), claim(44, 3)] {
                host.send(&frame).await.unwrap();
            }
        });

        assert_eq!(
            node.catalogue(count.unwrap()),
            [(MY_ADDRESS, MY_NAME.raw()), (42, 1), (43, 2), (44, 3)]
        );
        let seen = node
            .seen
            .iter()
            .map(|frame| frame.id.source_address())
            .collect::<Vec<_>>();
        assert_eq!(seen, [66, 42, 43, 99, 44]);
        // The node also answers its own global request, and sends nothing else.
        assert_eq!(next_sent(&mut node.host).await, (CLAIM, MY_ADDRESS));
        assert!(node.host.try_recv().is_none());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_address_lost_during_discovery_is_given_up() {
    with_node(core::future::pending(), async |mut node| {
        let mut host = node.host.clone();
        let (count, ()) = tokio::join!(node.discover(), async {
            assert_eq!(next_sent(&mut host).await, (REQUEST, MY_ADDRESS));
            assert_eq!(next_sent(&mut host).await, (CLAIM, MY_ADDRESS));
            host.send(&claim(MY_ADDRESS, LOWER_NAME)).await.unwrap();
            // Cannot Claim, after its NAME-seeded delay.
            assert_eq!(next_sent(&mut host).await, (CLAIM, 254));
        });

        assert_eq!(count, None);
        assert_eq!(node.handle.claimed_address(), None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_address_contested_during_discovery_is_defended() {
    with_node(core::future::pending(), async |mut node| {
        let mut host = node.host.clone();
        let (count, ()) = tokio::join!(node.discover(), async {
            assert_eq!(next_sent(&mut host).await, (REQUEST, MY_ADDRESS));
            // Its answer to its own request, not yet the defence.
            assert_eq!(next_sent(&mut host).await, (CLAIM, MY_ADDRESS));
            host.send(&claim(MY_ADDRESS, HIGHER_NAME)).await.unwrap();
            assert_eq!(next_sent(&mut host).await, (CLAIM, MY_ADDRESS));
        });

        // The losing rival is not listed at the address this node defended.
        assert_eq!(
            node.catalogue(count.unwrap()),
            [(MY_ADDRESS, MY_NAME.raw())]
        );
        assert_eq!(node.handle.claimed_address(), Some(MY_ADDRESS));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_request_queued_from_a_lost_address_is_never_sent() {
    with_node(core::future::pending(), async |mut node| {
        // The runner has not read it yet: the address is still published.
        node.host
            .send(&claim(MY_ADDRESS, LOWER_NAME))
            .await
            .unwrap();
        assert_eq!(node.handle.claimed_address(), Some(MY_ADDRESS));

        assert_eq!(node.discover().await, None);
        assert_eq!(next_sent(&mut node.host).await, (CLAIM, 254));
        assert!(node.host.try_recv().is_none());
    })
    .await;
}

#[tokio::test(start_paused = true)]
// A frame ready exactly at the deadline is covered by the engine's own tests.
async fn discovery_ends_on_time_under_sustained_reception() {
    with_node(core::future::pending(), async |mut node| {
        let mut host = node.host.clone();
        let start = Instant::now();
        let count = tokio::select! {
            count = node.discover() => count,
            _ = async {
                loop {
                    host.send(&data_frame()).await.unwrap();
                    sleep(Duration::from_millis(1)).await;
                }
            } => unreachable!(),
        };

        assert_eq!(count, Some(1));
        assert!((300..=302).contains(&start.elapsed().as_millis()));
        assert!(node.seen.len() >= 299, "{} frames", node.seen.len());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_runner_stopped_during_discovery_ends_it_without_a_catalogue() {
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let stopped = async { stopped.await.unwrap() };
    with_node(stopped, async |mut node| {
        let mut host = node.host.clone();
        let start = Instant::now();
        let (count, ()) = tokio::join!(timeout(Duration::from_secs(1), node.discover()), async {
            assert_eq!(next_sent(&mut host).await, (REQUEST, MY_ADDRESS));
            stop.send(()).unwrap();
        });
        assert_eq!(count.expect("discovery must end"), None);
        // Only tokio closes the channel; embassy waits for the end of the window.
        assert_eq!(
            start.elapsed() < Duration::from_millis(300),
            cfg!(feature = "tokio")
        );
    })
    .await;
}
