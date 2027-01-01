//! Address supervisor built on top of [`AddressManager`] for Tokio runtime.
//!
//! It keeps the claiming state-machine alive and optionally offers:
//!
//! * a transmission handle (`AddressHandle`) to queue frames/PGNs;
//! * a frame receiver (`AddressFrames`) to pull incoming traffic, unfiltered.
//!
//! This implementation uses `tokio::sync::mpsc` channels.

use core::fmt::Debug;
use core::task::{Context, Poll};
use std::sync::Arc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::mpsc::{channel, Receiver, Sender};

use crate::error::ClaimFault;
use crate::infra::codec::traits::PgnData;
use crate::protocol::management::address_claiming::engine::{ClaimEvent, ClaimStatus};
use crate::protocol::management::address_supervisor::{
    runner, AddressHandleError, AddressSupervisorRunError, ClaimedAddress, SupervisorCommand,
};
use crate::protocol::management::{address_manager::AddressManager, iso_name::IsoName};
use crate::protocol::transport::can_frame::CanFrame;
use crate::protocol::transport::fast_packet::MAX_FAST_PACKET_PAYLOAD;
use crate::protocol::transport::traits::can_bus::CanBus;
use crate::protocol::transport::traits::korri_timer::KorriTimer;

/// Service assembling the supervisor components.
///
/// `N` is the number of Controller Applications, taken from the
/// [`AddressManager`]. Each one gets its own handle and command channel; the
/// incoming frames channel is shared.
pub struct AddressService<'a, C: CanBus, T: KorriTimer, const N: usize = 1>
where
    C::Error: Debug,
{
    manager: AddressManager<'a, C, T, N>,
    command_rx: [Option<Receiver<SupervisorCommand>>; N],
    frame_tx: Option<Sender<CanFrame>>,
    handles: [Option<AddressHandle>; N],
    frames: Option<AddressFrames>,
    claimed: [Arc<ClaimedAddress>; N],
}

impl<'a, C, T> AddressService<'a, C, T>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    /// Convenience helper: build the manager and the service in one call.
    /// The claim itself happens under [`AddressRunner::drive`].
    pub fn with_name(
        can_bus: C,
        timer: T,
        my_name: IsoName,
        strategy: crate::protocol::management::address_claiming::AddressClaimStrategy<'a>,
        cmd_cap: usize,
        frame_cap: usize,
    ) -> Result<Self, ClaimFault> {
        let manager = AddressManager::new(can_bus, timer, my_name, strategy)?;
        Ok(Self::new(manager, cmd_cap, frame_cap))
    }

    /// Split into handle/receiver/runner components.
    pub fn into_parts(self) -> AddressServiceParts<'a, C, T> {
        let MultiAddressServiceParts {
            handles: [handle],
            frames,
            runner,
        } = self.into_multi_parts();
        AddressServiceParts {
            handle,
            frames,
            runner,
        }
    }
}

impl<'a, C, T, const N: usize> AddressService<'a, C, T, N>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    /// Wrap an already-initialised [`AddressManager`].
    ///
    /// `cmd_cap` sizes the command channel of **each** Controller Application.
    pub fn new(manager: AddressManager<'a, C, T, N>, cmd_cap: usize, frame_cap: usize) -> Self {
        let claimed: [Arc<ClaimedAddress>; N] =
            core::array::from_fn(|_| Arc::new(ClaimedAddress::new()));

        let mut handles: [Option<AddressHandle>; N] = core::array::from_fn(|_| None);
        let command_rx = core::array::from_fn(|index| {
            if cmd_cap == 0 {
                return None;
            }
            let (tx, rx) = channel(cmd_cap);
            handles[index] = Some(AddressHandle {
                sender: tx,
                claimed: Arc::clone(&claimed[index]),
            });
            Some(rx)
        });

        let (frame_tx, frame_rx) = if frame_cap > 0 {
            let (tx, rx) = channel(frame_cap);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };

        Self {
            manager,
            command_rx,
            frame_tx,
            handles,
            frames: frame_rx.map(|rx| AddressFrames { receiver: rx }),
            claimed,
        }
    }

    /// Split into one handle per Controller Application, in the order given to
    /// [`AddressManager::with_controllers`], the shared receiver, and the runner.
    pub fn into_multi_parts(self) -> MultiAddressServiceParts<'a, C, T, N> {
        MultiAddressServiceParts {
            handles: self.handles,
            frames: self.frames,
            runner: AddressRunner {
                manager: self.manager,
                command_rx: self.command_rx,
                frame_tx: self.frame_tx,
                claimed: self.claimed,
            },
        }
    }
}

/// Bundle returned by [`AddressService::into_parts`].
pub struct AddressServiceParts<'a, C, T>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    pub handle: Option<AddressHandle>,
    pub frames: Option<AddressFrames>,
    pub runner: AddressRunner<'a, C, T>,
}

/// Bundle returned by [`AddressService::into_multi_parts`].
pub struct MultiAddressServiceParts<'a, C, T, const N: usize>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    /// One per Controller Application, in construction order.
    pub handles: [Option<AddressHandle>; N],
    pub frames: Option<AddressFrames>,
    pub runner: AddressRunner<'a, C, T, N>,
}

/// Runner that drives the supervisor loop.
pub struct AddressRunner<'a, C, T, const N: usize = 1>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    manager: AddressManager<'a, C, T, N>,
    command_rx: [Option<Receiver<SupervisorCommand>>; N],
    frame_tx: Option<Sender<CanFrame>>,
    claimed: [Arc<ClaimedAddress>; N],
}

impl<'a, C, T, const N: usize> AddressRunner<'a, C, T, N>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    /// Drive address claiming and application traffic. The runner does not
    /// race a driver send against reception or a deadline.
    pub async fn drive(self) -> Result<(), AddressSupervisorRunError<C::Error>> {
        self.drive_with_claim_events(|_, _| {}).await
    }

    /// Like [`Self::drive`], but calls `on_event` with the Controller Application
    /// index and event after publishing its status. The callback must not block.
    pub async fn drive_with_claim_events(
        mut self,
        on_event: impl FnMut(usize, ClaimEvent),
    ) -> Result<(), AddressSupervisorRunError<C::Error>> {
        let command_rx = &mut self.command_rx;
        let frame_tx = &mut self.frame_tx;
        runner::drive(
            &mut self.manager,
            self.claimed.each_ref().map(Arc::as_ref),
            |start, cx| poll_commands(command_rx, start, cx),
            |frame| forward_frame(frame_tx, frame),
            on_event,
        )
        .await
    }
}

/// Hand the frame to the application, or drop it.
///
/// Never awaits: a full channel must not delay the action the engine just
/// decided. Application traffic is sacrificial, address management is not.
fn forward_frame(frame_tx: &mut Option<Sender<CanFrame>>, frame: CanFrame) {
    let Some(tx) = frame_tx.as_ref() else {
        return;
    };
    match tx.try_send(frame) {
        Ok(()) => {}
        // dropped silently. A count belongs on `AddressFrames`,
        // where the consumer that cares about the gap actually lives.
        Err(TrySendError::Full(_)) => {}
        Err(TrySendError::Closed(_)) => *frame_tx = None,
    }
}

/// First command ready, scanning from `start`, with the index of its channel.
/// Ignore closed or absent channels.
fn poll_commands(
    command_rx: &mut [Option<Receiver<SupervisorCommand>>],
    start: usize,
    cx: &mut Context<'_>,
) -> Poll<(usize, SupervisorCommand)> {
    let count = command_rx.len();
    for offset in 0..count {
        let index = (start + offset) % count;
        if let Some(rx) = command_rx[index].as_mut() {
            if let Poll::Ready(received) = rx.poll_recv(cx) {
                if let Some(command) = received {
                    return Poll::Ready((index, command));
                }
                command_rx[index] = None;
            }
        }
    }
    Poll::Pending
}

/// Clear the published addresses when the runner goes away.
///
/// The runner is the only thing defending those addresses. Once it is gone,
/// nobody answers a competing claim, so a handle still reporting `Some(142)`
/// would invite the application to emit from an address it no longer holds.
///
/// `Drop` rather than a cleanup at the end of `drive`: it also covers the task
/// being cancelled and the future being dropped, which no `?` can catch.
impl<'a, C, T, const N: usize> Drop for AddressRunner<'a, C, T, N>
where
    C: CanBus,
    C::Error: Debug,
    T: KorriTimer,
{
    fn drop(&mut self) {
        for claimed in &self.claimed {
            claimed.set(None);
        }
    }
}

/// Transmission handle (optional).
pub struct AddressHandle {
    sender: Sender<SupervisorCommand>,
    claimed: Arc<ClaimedAddress>,
}

impl AddressHandle {
    /// The current claim state, or `None` before the runner starts or after it stops.
    ///
    /// Best effort: see [`ClaimedAddress`].
    pub fn claim_status(&self) -> Option<ClaimStatus> {
        self.claimed.status()
    }

    /// The address this handle emits from, or `None` while none is held.
    ///
    /// Best effort: see [`ClaimedAddress`].
    pub fn claimed_address(&self) -> Option<u8> {
        self.claimed.get()
    }

    /// Queue a command built by the caller. Same contract as
    /// [`AddressHandle::send_pgn`]: it confirms queueing, not emission.
    pub async fn send_command(&self, command: SupervisorCommand) -> Result<(), AddressHandleError> {
        self.sender
            .send(command)
            .await
            .map_err(|_| AddressHandleError::RunnerGone)
    }

    /// Queue a frame. Returns once it is in the channel, without waiting for the
    /// runner to take it: see [`AddressHandle::send_pgn`].
    pub async fn send_raw_frame(&self, frame: &CanFrame) -> Result<(), AddressHandleError> {
        let command = SupervisorCommand::SendRawFrame(*frame);
        self.sender
            .send(command)
            .await
            .map_err(|_| AddressHandleError::RunnerGone)
    }

    /// Queue a PGN for the runner to emit.
    ///
    /// **This confirms queueing, not emission.** The runner may still refuse the
    /// command: no address acquired, a conflict between now and execution, or a
    /// `destination` that does not fit `pgn`. It is `None` for a broadcast PGN
    /// (PF ≥ 240) and `Some` for an addressed one, with 255 to reach everyone.
    /// A refusal is dropped, not returned here. Check
    /// [`AddressHandle::claimed_address`] before queueing if that matters.
    pub async fn send_pgn<P: PgnData>(
        &self,
        pgn_data: &P,
        pgn: u32,
        priority: u8,
        destination: Option<u8>,
    ) -> Result<(), AddressHandleError> {
        // Serialized straight into the command: a second buffer would cost
        // another 223 bytes of stack and a copy, for nothing.
        let mut payload = [0u8; MAX_FAST_PACKET_PAYLOAD];
        let len = pgn_data
            .to_payload(&mut payload)
            .map_err(|_| AddressHandleError::Serialization)?;

        let command = SupervisorCommand::SendPayload {
            pgn,
            priority,
            destination,
            len,
            payload,
        };

        self.sender
            .send(command)
            .await
            .map_err(|_| AddressHandleError::RunnerGone)
    }
}

/// Optional receiver returning incoming frames.
///
/// Nothing is filtered out. Address-claim traffic is included, so network
/// discovery can read it too. A frame is dropped rather than queued when this
/// channel is full: address management is never delayed by a slow consumer.
pub struct AddressFrames {
    receiver: Receiver<CanFrame>,
}

impl AddressFrames {
    pub async fn recv(&mut self) -> Option<CanFrame> {
        self.receiver.recv().await
    }
}
