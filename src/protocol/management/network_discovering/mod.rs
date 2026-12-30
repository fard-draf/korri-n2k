//! Network discovery: send an ISO Request (PGN 59904) and collect the Address
//! Claims (PGN 60928) that answer it.
//!
//! [`engine::AddressRequester`] does no I/O. It must never read the bus in place
//! of the claim engine: a claim it kept to itself would leave a lost address in
//! use, or a contested one undefended.
//!
//! # Behind an address supervisor
//!
//! The runner arbitrates every frame, then forwards it to `AddressFrames`. Feed
//! the requester from there, with a timer of your own. Under `tokio`:
//!
#![cfg_attr(feature = "tokio", doc = "```rust,no_run")]
#![cfg_attr(not(feature = "tokio"), doc = "```rust,ignore")]
//! use core::pin::pin;
//! use futures_util::future::{select, Either, FutureExt};
//! use korri_n2k::protocol::{
//!     management::{
//!         address_claiming::build_address_claim_frame,
//!         address_supervisor::{AddressFrames, AddressHandle},
//!         iso_name::IsoName,
//!         network_discovering::engine::{AddressRequester, RequestAction},
//!     },
//!     transport::{can_frame::CanFrame, traits::korri_timer::KorriTimer},
//! };
//!
//! /// `None`: no address held, address lost meanwhile, or runner stopped.
//! async fn discover(
//!     handle: &AddressHandle,
//!     frames: &mut AddressFrames,
//!     timer: &mut impl KorriTimer,
//!     my_name: IsoName,
//!     devices: &mut [(u8, IsoName)],
//!     mut on_frame: impl FnMut(CanFrame),
//! ) -> Option<usize> {
//!     let source = handle.claimed_address()?;
//!     // Claims queued before the request may be stale: keep them out.
//!     while let Some(Some(frame)) = frames.recv().now_or_never() {
//!         on_frame(frame);
//!     }
//!
//!     let mut requester = AddressRequester::new(source, devices);
//!     let Ok(RequestAction::Send(request)) = requester.poll(timer.now_ms(), None) else {
//!         return None;
//!     };
//!     handle.send_raw_frame(&request).await.ok()?;
//!     requester.tx_sent(timer.now_ms());
//!
//!     // List this node first, so that a rival losing its address is not listed there.
//!     let mut rx = Some(build_address_claim_frame(my_name, source));
//!     loop {
//!         match requester.poll(timer.now_ms(), rx.as_ref()).ok()? {
//!             RequestAction::Wait(ms) => {
//!                 rx = match select(pin!(frames.recv()), pin!(timer.delay_ms(ms))).await {
//!                     Either::Left((frame, _)) => {
//!                         // The only copy: the application needs it too.
//!                         on_frame(frame?);
//!                         frame
//!                     }
//!                     Either::Right(_) => None,
//!                 };
//!             }
//!             RequestAction::Done(count) => {
//!                 return (handle.claimed_address() == Some(source)).then_some(count);
//!             }
//!             RequestAction::Send(_) => return None,
//!         }
//!     }
//! }
//! ```
//!
//! Under `embassy`, the handle and frames types take a lifetime and a capacity,
//! `send_raw_frame` returns `()` and `recv` returns a plain `CanFrame`: drop
//! `.ok()?`, match `Some(frame)`, and use `on_frame(frame); Some(frame)`. A
//! stopped runner closes no channel there: queueing blocks once the command
//! channel is full, so bound the whole call with a timeout. Dropping it is safe.
//!
//! # What the catalogue does not prove
//!
//! `Done(n)` counts observed claims, this node's included when seeded as above.
//! It is not the number of devices present. Entries can be missing when:
//!
//! - the request left late or never. `send_raw_frame` confirms queueing only,
//!   while the 300 ms window starts at `tx_sent`. Queued commands go first, and
//!   a maximum Fast Packet takes at least 62 ms: discover while the queue is
//!   idle, or pass a later time to `tx_sent` to listen longer;
//! - `AddressFrames` overflowed: frames are dropped without a count;
//! - the buffer is full (`n == devices.len()`), or a peer answered late.
//!
//! An unchanged address does not prove the request was sent. With several
//! Controller Applications, `AddressFrames` returns the emitted request; with
//! one, nothing confirms it. Repeat the discovery when a missing peer matters.
//!
//! # Without a runtime
//!
//! Give each received frame to `AddressClaimEngine::poll` first, then to the
//! requester. Give the emitted request to `AddressClaimEngine::poll_local`, so
//! that this node answers it too.

/// The I/O-free discovery engine, same contract as the claim engine.
pub mod engine;
