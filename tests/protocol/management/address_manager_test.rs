//! Address manager construction. The claim and the emissions belong to the runner.
mod helpers {
    include!("../../helpers/mod.rs");
}

use helpers::{MockCanBus, MockTimer};
use korri_n2k::{
    error::ClaimFault,
    protocol::management::{
        address_claiming::AddressClaimStrategy, address_manager::AddressManager, iso_name::IsoName,
    },
};

const AAC_NAME: u64 = 0xF234567890ABCDEF; // MSB set -> Arbitrary Address Capable
const SAC_NAME: u64 = 0x0234567890ABCDEF; // MSB clear -> single address capable

fn manager(
    bus: MockCanBus,
    my_name: u64,
    strategy: AddressClaimStrategy<'_>,
) -> Result<AddressManager<'_, MockCanBus, MockTimer>, ClaimFault> {
    AddressManager::new(bus, MockTimer::new(), IsoName::from_raw(my_name), strategy)
}

#[tokio::test]
async fn test_manager_rejects_a_name_inconsistent_with_the_strategy() {
    let (dut_bus, _host_bus) = MockCanBus::create_pair();

    // Arbitrary requires the AAC bit; a SAC name cannot walk the address range.
    let strategy = AddressClaimStrategy::Arbitrary { preferred: 42 };
    let result = manager(dut_bus, SAC_NAME, strategy);

    assert!(matches!(result, Err(ClaimFault::InconsistentStrategy)));
}

#[tokio::test]
async fn test_manager_accepts_a_name_consistent_with_the_strategy() {
    let (dut_bus, _host_bus) = MockCanBus::create_pair();
    let strategy = AddressClaimStrategy::Arbitrary { preferred: 42 };

    assert!(manager(dut_bus, AAC_NAME, strategy).is_ok());
}
