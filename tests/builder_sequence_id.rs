//! The Fast Packet sequence identifier comes from one counter shared by the whole process.
//! This test sits in a binary of its own: any other `FastPacketBuilder::new` running in
//! parallel (a lib unit test, an integration test) takes a value from that counter between
//! the two constructions below, and seven of them make the two identifiers equal modulo 8
//! without any bug in the counter.
use korri_n2k::protocol::transport::fast_packet::builder::FastPacketBuilder;

#[test]
/// Consecutive messages must receive distinct Fast Packet sequence identifiers.
fn test_builder_sequence_id_progresses_between_messages() {
    let payload = [0x55; 10];

    let mut first_iter = FastPacketBuilder::new(129040, 50, None, &payload).build();
    let first_header = first_iter.next().unwrap().unwrap().data[0];

    let mut second_iter = FastPacketBuilder::new(129040, 50, None, &payload).build();
    let second_header = second_iter.next().unwrap().unwrap().data[0];

    // Bits 5-7: sequence identifier, bits 0-4: frame index (0 for the first frame)
    assert_eq!(first_header & 0x1F, 0);
    assert_eq!(second_header & 0x1F, 0);
    assert_ne!(first_header & 0xE0, second_header & 0xE0);
}
