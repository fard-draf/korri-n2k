//! Validate network discovery by simulating Address Claim responses.
use korri_n2k::protocol::constants::iso_delay::REQUEST_DELAY_MS;
use korri_n2k::protocol::management::address_claiming::build_address_claim_frame;
use korri_n2k::protocol::management::iso_name::IsoName;
use korri_n2k::protocol::management::network_discovering::engine::{
    AddressRequester, NameSeenAtTwoAddresses, RequestAction,
};
use korri_n2k::protocol::transport::can_frame::CanFrame;
use korri_n2k::protocol::transport::can_id::CanId;

fn assert_catalogue<const N: usize>(claims: &[(u8, u64)], expected: &[(u8, u64)]) {
    let mut devices = [(0, IsoName::from_raw(0)); N];
    let mut requester = AddressRequester::new(17, &mut devices);
    assert!(matches!(
        requester.poll(0, None),
        Ok(RequestAction::Send(_))
    ));
    requester.tx_sent(0);

    for (i, &(source, name)) in claims.iter().enumerate() {
        let now_ms = i as u64 + 1;
        let frame = build_address_claim_frame(IsoName::from_raw(name), source);
        assert!(matches!(
            requester.poll(now_ms, Some(&frame)),
            Ok(RequestAction::Wait(delay)) if u64::from(delay) + now_ms == u64::from(REQUEST_DELAY_MS)
        ));
    }

    let Ok(RequestAction::Done(count)) = requester.poll(u64::from(REQUEST_DELAY_MS), None) else {
        panic!("discovery did not finish at its deadline");
    };
    assert_eq!(count, expected.len());
    devices[..count].sort_unstable();
    for (&(source, name), &expected_entry) in devices[..count].iter().zip(expected) {
        assert_eq!((source, name.raw()), expected_entry);
    }
}

#[test]
fn discovery_keeps_address_winner_and_relists_loser_at_new_address() {
    assert_catalogue::<2>(&[(42, 200), (42, 100), (43, 200)], &[(42, 100), (43, 200)]);
}

#[test]
fn discovery_moves_known_name_when_full_without_evicting_unrelated_name() {
    assert_catalogue::<2>(
        &[(42, 200), (44, 300), (45, 50), (43, 200), (43, 200)],
        &[(43, 200), (44, 300)],
    );
}

#[test]
fn discovery_arbitrates_an_occupied_address_when_full() {
    assert_catalogue::<1>(&[(42, 200), (42, 100), (42, 300)], &[(42, 100)]);
}

#[test]
fn discovery_drops_old_address_when_move_loses() {
    assert_catalogue::<2>(&[(42, 200), (43, 100), (43, 200)], &[(43, 100)]);
}

#[test]
fn discovery_reuses_the_freed_slot_when_move_wins_at_an_occupied_address() {
    for first_two in [[(42, 100), (43, 200)], [(43, 200), (42, 100)]] {
        assert_catalogue::<2>(
            &[first_two[0], first_two[1], (43, 100), (44, 300)],
            &[(43, 100), (44, 300)],
        );
    }
}

#[test]
fn discovery_cannot_claim_removes_only_matching_name_when_full() {
    let claims = [(42, 200), (43, 100), (254, 300), (254, 200), (44, 300)];
    assert_catalogue::<2>(&claims[..3], &[(42, 200), (43, 100)]);
    assert_catalogue::<2>(&claims, &[(43, 100), (44, 300)]);
}

#[test]
fn discovery_accepts_an_empty_catalogue_buffer() {
    assert_catalogue::<0>(&[(42, 100), (43, 100), (254, 100)], &[]);
}

fn assert_diagnostics(claims: &[(u8, u64, Option<u8>)]) {
    let mut devices = [(0, IsoName::from_raw(0)); 2];
    let mut requester = AddressRequester::new(17, &mut devices);
    assert!(matches!(
        requester.poll(0, None),
        Ok(RequestAction::Send(_))
    ));
    requester.tx_sent(0);

    for (i, &(source, raw_name, expected)) in claims.iter().enumerate() {
        let name = IsoName::from_raw(raw_name);
        let frame = build_address_claim_frame(name, source);
        let (_, diagnostic) = requester
            .poll_with_diagnostic(i as u64 + 1, Some(&frame))
            .unwrap();
        assert_eq!(
            diagnostic,
            expected.map(|previous_address| NameSeenAtTwoAddresses {
                name,
                previous_address,
                observed_address: source,
            })
        );
    }
    let (_, diagnostic) = requester
        .poll_with_diagnostic(claims.len() as u64 + 1, None)
        .unwrap();
    assert_eq!(diagnostic, None);
}

#[test]
fn discovery_reports_a_name_seen_at_a_second_address_only_on_that_poll() {
    assert_diagnostics(&[(42, 200, None), (43, 200, Some(42)), (43, 200, None)]);
}

#[test]
fn discovery_reports_a_name_seen_at_a_second_address_even_when_move_loses() {
    assert_diagnostics(&[(42, 200, None), (43, 100, None), (43, 200, Some(42))]);
}

#[test]
fn discovery_does_not_report_a_repeated_claim_or_new_address_after_observed_loss() {
    assert_diagnostics(&[
        (42, 200, None),
        (42, 200, None),
        (42, 100, None),
        (43, 200, None),
        (254, 200, None),
        (44, 200, None),
    ]);
}

#[test]
fn discovery_requests_from_the_held_address_and_ignores_other_traffic() {
    let mut devices = [(0, IsoName::from_raw(0)); 5];
    let mut requester = AddressRequester::new(17, &mut devices);
    let Ok(RequestAction::Send(request)) = requester.poll(0, None) else {
        panic!("a request must come first");
    };
    assert_eq!(request.id.pgn(), 59904);
    assert_eq!(request.id.source_address(), 17);
    requester.tx_sent(0);

    let unrelated = CanFrame {
        id: CanId::builder(129025, 248).build().unwrap(),
        data: [0; 8],
        len: 8,
    };
    for frame in [
        build_address_claim_frame(IsoName::from_raw(1), 42),
        build_address_claim_frame(IsoName::from_raw(2), 100),
        unrelated,
        build_address_claim_frame(IsoName::from_raw(3), 200),
    ] {
        assert!(matches!(
            requester.poll(1, Some(&frame)),
            Ok(RequestAction::Wait(_))
        ));
    }
    assert!(matches!(
        requester.poll(u64::from(REQUEST_DELAY_MS), None),
        Ok(RequestAction::Done(3))
    ));
    assert_eq!(
        devices[..3].iter().map(|d| d.0).collect::<Vec<_>>(),
        [42, 100, 200]
    );
}
