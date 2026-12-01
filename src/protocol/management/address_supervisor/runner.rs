use core::{
    future::poll_fn,
    task::{Context, Poll},
};

use futures_util::{
    future::{select, Either},
    pin_mut,
};

use super::{AddressSupervisorRunError, ClaimedAddress, SupervisorCommand};
use crate::protocol::{
    management::{address_claiming::engine::ClaimEvent, address_manager::AddressManager},
    transport::{
        can_frame::CanFrame,
        fast_packet::{
            builder::{FastPacketBuilder, FrameCursor},
            MAX_FAST_PACKET_PAYLOAD,
        },
        traits::{can_bus::CanBus, korri_timer::KorriTimer},
        FAST_PACKET_INTER_FRAME_DELAY_MS,
    },
};

const EXTERNAL_RX_QUOTA: usize = 8;

#[derive(Clone, Copy)]
enum FragmentGap {
    Relative { accepted_at_ms: u64 },
    Rounded { accepted_at_ms: u64 },
    Ready,
}

impl FragmentGap {
    fn interrupt(&mut self) {
        if let Self::Relative { accepted_at_ms } = *self {
            *self = Self::Rounded { accepted_at_ms };
        }
    }

    fn remaining_ms(self, now: u64) -> u32 {
        let accepted_at_ms = match self {
            Self::Relative { accepted_at_ms } | Self::Rounded { accepted_at_ms } => accepted_at_ms,
            Self::Ready => return 0,
        };
        // After interruption, count nominal elapsed milliseconds from the
        // tick after acceptance, never from the latest receive.
        let elapsed_ms = now.saturating_sub(accepted_at_ms).saturating_sub(1);
        let full_gap = FAST_PACKET_INTER_FRAME_DELAY_MS;
        if elapsed_ms >= u64::from(full_gap) {
            0
        } else if matches!(self, Self::Relative { .. }) {
            full_gap
        } else {
            full_gap - elapsed_ms as u32
        }
    }
}

struct ActivePayload {
    controller: usize,
    source: u8,
    cursor: FrameCursor,
    len: usize,
    payload: [u8; MAX_FAST_PACKET_PAYLOAD],
}

pub(super) async fn drive<C: CanBus, T: KorriTimer, const N: usize>(
    manager: &mut AddressManager<'_, C, T, N>,
    claimed: [&ClaimedAddress; N],
    mut poll_commands: impl FnMut(usize, &mut Context<'_>) -> Poll<(usize, SupervisorCommand)>,
    mut forward: impl FnMut(CanFrame),
    mut on_event: impl FnMut(usize, ClaimEvent),
) -> Result<(), AddressSupervisorRunError<C::Error>> {
    let mut rx = None;
    let mut local = None;
    let mut loopback = [None; N];
    let mut next_command = 0;
    let mut external_rx = 0;
    let mut active: Option<ActivePayload> = None;
    let mut fragment_gap = FragmentGap::Ready;

    'engines: loop {
        let outputs = manager.poll_all(rx.as_ref(), local, &loopback);
        if active
            .as_ref()
            .is_some_and(|tx| outputs[tx.controller].status.claimed_address() != Some(tx.source))
        {
            // Discard the cursor even if this controller later reclaims its SA.
            active = None;
        }
        // Publish before awaiting any sends, including address-claim defences.
        for (index, (claimed, output)) in claimed.iter().zip(&outputs).enumerate() {
            claimed.set(Some(output.status));
            if let Some(event) = output.event {
                on_event(index, event);
            }
        }
        if let Some(frame) = rx.take() {
            if local.is_none() {
                external_rx = (external_rx + 1).min(EXTERNAL_RX_QUOTA);
                forward(frame);
            }
        }
        let claim_at_ms = manager
            .emit_all(&outputs, &mut loopback, &mut |frame| {
                if N > 1 {
                    forward(*frame);
                }
            })
            .await
            .map_err(AddressSupervisorRunError::Send)?;

        // Deliver claims already accepted by the driver before more bus RX.
        if let Some((index, frame)) = loopback
            .iter_mut()
            .enumerate()
            .find_map(|(index, frame)| frame.take().map(|frame| (index, frame)))
        {
            rx = Some(frame);
            local = Some(index);
            continue;
        }
        local = None;

        loop {
            let now = manager.now_ms();
            // Never use the quota to bypass a conflict ready at an engine deadline.
            if claim_at_ms.is_some_and(|at| at <= now) {
                fragment_gap.interrupt();
                rx = manager
                    .recv_until(claim_at_ms)
                    .await
                    .map_err(AddressSupervisorRunError::Receive)?;
                continue 'engines;
            }

            if let Some(tx) = active.as_mut() {
                let quota_spent = external_rx == EXTERNAL_RX_QUOTA;
                let gap_ms = fragment_gap.remaining_ms(now);
                if !quota_spent || gap_ms > 0 {
                    let claim_ms = claim_at_ms.map(|at| at - now);
                    let wait_ms = claim_ms.map_or(gap_ms, |ms| ms.min(u64::from(gap_ms)) as u32);
                    let fragment_first =
                        quota_spent && claim_ms.is_none_or(|ms| u64::from(gap_ms) < ms);
                    rx = manager
                        .recv_or_delay(Some(wait_ms), fragment_first)
                        .await
                        .map_err(AddressSupervisorRunError::Receive)?;
                    if rx.is_none() && wait_ms == gap_ms {
                        fragment_gap = FragmentGap::Ready;
                    } else {
                        fragment_gap.interrupt();
                    }
                    let now = manager.now_ms();
                    if claim_at_ms.is_some_and(|at| at <= now) {
                        if fragment_first && rx.is_none() {
                            // Also check RX if the executor woke us after both deadlines.
                            continue;
                        }
                        continue 'engines;
                    }
                    if fragment_gap.remaining_ms(now) > 0 || (rx.is_some() && !quota_spent) {
                        continue 'engines;
                    }
                }

                let frame = tx
                    .cursor
                    .next(&tx.payload[..tx.len])
                    .expect("active payload has a fragment");
                fragment_gap = FragmentGap::Relative {
                    accepted_at_ms: send_application_frame(manager, frame, &mut forward).await?,
                };
                external_rx = 0;
                if !tx.cursor.has_remaining(tx.len) {
                    active = None;
                }
                // A frame can wake us at the rounded target before the relative
                // sleep wakes. With the quota spent, process it after this fragment.
                if rx.is_some() {
                    continue 'engines;
                }
                continue;
            }

            // Give queued commands a rotating turn even while the bus stays readable.
            let mut command = None;
            if external_rx == EXTERNAL_RX_QUOTA {
                external_rx = 0;
                if let Poll::Ready(value) =
                    poll_fn(|cx| Poll::Ready(poll_commands(next_command, cx))).await
                {
                    command = Some(value);
                }
            }
            let (index, command) = match command {
                Some(command) => command,
                None => {
                    let commands = poll_fn(|cx| poll_commands(next_command, cx));
                    let recv = manager.recv_until(claim_at_ms);
                    pin_mut!(commands, recv);
                    match select(recv, commands).await {
                        Either::Left((frame, _)) => {
                            rx = frame.map_err(AddressSupervisorRunError::Receive)?;
                            continue 'engines;
                        }
                        Either::Right((command, _)) => command,
                    }
                }
            };
            next_command = (index + 1) % N;
            external_rx = 0;
            let Some(frame) = prepare_command(
                manager.claimed_address_at(index),
                index,
                command,
                &mut active,
            ) else {
                #[cfg(feature = "defmt")]
                defmt::warn!("supervisor command rejected");
                continue;
            };
            fragment_gap = FragmentGap::Relative {
                accepted_at_ms: send_application_frame(manager, frame, &mut forward).await?,
            };
            // A raw or single-frame payload may be an ISO Request. Multi-frame
            // payloads are forwarded to sibling applications but not looped back.
            if active.is_none() {
                rx = Some(frame);
                local = Some(index);
                continue 'engines;
            }
        }
    }
}

fn prepare_command(
    claimed: Option<u8>,
    controller: usize,
    command: SupervisorCommand,
    active: &mut Option<ActivePayload>,
) -> Option<CanFrame> {
    let source = claimed?;
    match command {
        SupervisorCommand::SendRawFrame(frame) => {
            (frame.id.source_address() == source && frame.len <= frame.data.len()).then_some(frame)
        }
        SupervisorCommand::SendPayload {
            pgn,
            priority,
            destination,
            len,
            payload,
        } => {
            let bytes = payload.get(..len)?;
            let mut cursor = FastPacketBuilder::new(pgn, source, destination, bytes)
                .with_priority(priority)
                .into_cursor()
                .ok()?;
            let first = cursor.next(bytes)?;
            if cursor.has_remaining(len) {
                *active = Some(ActivePayload {
                    controller,
                    source,
                    cursor,
                    len,
                    payload,
                });
            }
            Some(first)
        }
    }
}

async fn send_application_frame<C: CanBus, T: KorriTimer, const N: usize>(
    manager: &mut AddressManager<'_, C, T, N>,
    frame: CanFrame,
    forward: &mut impl FnMut(CanFrame),
) -> Result<u64, AddressSupervisorRunError<C::Error>> {
    manager
        .emit_raw(&frame)
        .await
        .map_err(AddressSupervisorRunError::Send)?;
    let accepted_at_ms = manager.now_ms();
    if N > 1 {
        forward(frame);
    }
    Ok(accepted_at_ms)
}
