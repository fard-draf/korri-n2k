//! Claims `DUT_ADDRESS`, then reassembles with the library the `MESSAGE_COUNT` Fast Packet
//! messages the host injects from `INJECTOR_ADDRESS`. Exit 0 when all arrive intact, in order
//! (`injected_payload`), before the deadline; 1 on a corrupt message or at the deadline.
#![no_std]
#![no_main]

use korri_hil_firmware::{MESSAGE_COUNT, bring_up, receive_expected, runner_task, wait_claimed};

#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) {
    let (runner, handle, frames) = bring_up();
    spawner.spawn(runner_task(runner)).expect("spawn runner");
    wait_claimed(&handle).await;
    defmt::info!("ready");

    let expected: [u8; MESSAGE_COUNT as usize] = core::array::from_fn(|i| i as u8);
    receive_expected(frames, &expected).await
}
