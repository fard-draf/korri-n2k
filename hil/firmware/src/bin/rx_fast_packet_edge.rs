//! Claims `DUT_ADDRESS`, then reassembles the five Fast Packet messages the host injects from
//! `INJECTOR_ADDRESS`: one whose last frame holds exactly its bytes (DLC 7), one whose first
//! frame is cut after its header, one whose last frame is a byte short, a padded one, and one
//! whose continuations come in reverse order.
//! Exit 0 when the application receives `EDGE_DELIVERED` intact and nothing else, in order;
//! 1 on a message that must have been dropped, a corrupt one, or at the deadline.
#![no_std]
#![no_main]

use korri_hil_firmware::{EDGE_DELIVERED, bring_up, receive_expected, runner_task, wait_claimed};

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let (runner, handle, frames) = bring_up();
    spawner.spawn(runner_task(runner)).expect("spawn runner");
    wait_claimed(&handle).await;
    defmt::info!("ready");

    receive_expected(frames, &EDGE_DELIVERED).await
}
