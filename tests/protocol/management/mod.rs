//! Validate address-management and network-discovery logic.
#[cfg(feature = "tokio")]
mod address_claiming_test;
#[cfg(any(feature = "embassy", feature = "tokio"))]
mod address_manager_test;
#[cfg(all(feature = "embassy", not(feature = "tokio")))]
mod address_supervisor_test;

#[cfg(any(feature = "embassy", feature = "tokio"))]
mod commanded_address_test;
#[cfg(any(feature = "embassy", feature = "tokio"))]
mod fast_packet_runner_test;
mod network_discovering_test;
#[cfg(any(feature = "embassy", feature = "tokio"))]
mod supervised_discovery_test;
#[cfg(feature = "tokio")]
mod supervisor_tokio_test;
