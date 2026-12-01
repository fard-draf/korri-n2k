//! Claims `DUT_ADDRESS`, then reassembles the five Fast Packet messages the host injects from
//! `INJECTOR_ADDRESS`: one whose last frame holds exactly its bytes (DLC 7), one whose first
//! frame is cut after its header, one whose last frame is a byte short, a padded one, and one
//! whose continuations come in reverse order.
//! Exit 0 only when all frames arrive in the expected order and DLC, the truncated frames
//! are rejected without session expiry, and messages 0, 3 and 4 are delivered intact.
#![no_std]
#![no_main]

use korri_hil_firmware::{bring_up, receive_edge, runner_task, wait_claimed};

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let (runner, handle, frames) = bring_up();
    spawner.spawn(runner_task(runner)).expect("spawn runner");
    wait_claimed(&handle).await;
    defmt::info!("ready");

    receive_edge(frames).await
}
