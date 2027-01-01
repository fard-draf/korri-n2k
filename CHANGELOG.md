# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/) and the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

This cycle moves the bundled CANboat database from v7.1.0 (schema 2.5.0) to
v9.1.0 (schema 2.8.0). Most of what follows is the generated code tracking
upstream: renamed lookups, corrected layouts, new variants. The engine gains
`MinLength`, so a device built against an older layout of a PGN is decoded
instead of rejected.

### Added
- `CanId::is_for(address)`: whether a node holding that address is a recipient,
  be it named, or reached by a global or a broadcast frame.
- Nine PGNs in `full-pgns`, previously left out because the type of their
  repeating group had the name of another PGN's: 127504, 129816, 130067,
  130068, 130069, 130071, 130072, 130074 and 130581.
- PGN 65280, manufacturer proprietary single frame, in `full-pgns`: it was left
  out for a failure that no longer occurs. `full-pgns` now has 325 PGNs.
- `AddressRequester::poll_with_diagnostic` reports `NameSeenAtTwoAddresses`
  when a NAME still in the discovery catalogue is observed at another address.
  This is not proof of two devices. The existing `poll` keeps its signature
  and does not return diagnostics.
- Opt-in ISO Commanded Address (PGN 65240) reception with `embassy` or `tokio`:
  `AddressManager::with_commanded_address_rx()` enables one global BAM receive
  session per manager, independent of the PGN manifest. The exact NAME selects
  one Controller Application. A command does not interrupt an ongoing claim;
  a lost commanded attempt falls back to the configured strategy. There is no
  Commanded Address BAM transmission.
- `AddressRunner::drive_with_claim_events` in both runtimes. Applications can
  persist a commanded preference on `ClaimEvent::CommandedAddressAcquired`, sent
  once after arbitration succeeds. `ClaimEvent::NameConflict` independently
  reports a same-NAME claim from the bus, including while an address stays held.
- PGN 59392, ISO Acknowledgement, in the default and full manifests. Nothing
  sends it yet: answering a Request with a NAK is not part of this change.
- `MinLength` support. A payload shorter than `Length` but at least
  `MinLength` long now decodes, its missing tail read as 0xFF, the N2K "not
  available" value. NMEA 2000 keeps appending fields to existing PGNs, devices
  built against the earlier layout keep sending it, and CANboat 9.1.0 now
  publishes that shorter form. The default manifest has six such PGNs: 126996,
  129038, 129039, 129794, 129809 and 129810. `full-pgns` adds 127258, 127506
  and 129793. Below `MinLength`, an absent field is still missing data and
  still an error.
- `PgnDescriptor::min_length`, carrying that bound.
- Several logical addresses on one node. `AddressManager::with_controllers`
  takes one `(IsoName, AddressClaimStrategy)` per Controller Application; a
  single runner drives them all on one bus. `into_multi_parts()` returns one
  `AddressHandle` per Controller Application and a shared `AddressFrames`.
  Under embassy, `AddressService::with_controllers` takes one command channel
  and one `ClaimedAddress` per Controller Application, and panics if two share
  one. Local emissions are looped back, so two local NAMEs aiming at the same
  address arbitrate as two devices would, siblings see each other's traffic on
  `AddressFrames` (Fast Packet included), and a Controller Application answers
  its own global Request for Address Claim, as J1939-21 requires.
  Single-address code is unchanged.
- The `ADDRESS` field type, new in CANboat 9.1.0 for a one-byte bus address.
  It maps to `Number`. Its 20 fields were plain `NUMBER` in 7.1.0 and would
  otherwise have fallen through to `Unimplemented`. All are `full-pgns` only:
  65240, 65332, 130840, 130845, 130846, 130850 and 130851.
- INDIRECT_LOOKUP fields wider than 8 bits. `FUSION_SETTING_VALUE`, used by
  126720 and 130820, is the first: both halves of its key ride in 32-bit
  fields. Such a field is now typed by its bit length instead of always `u8`,
  and the encoder writes its raw value instead of the low byte alone. The
  generated `get_` helper returns `None` when either half does not fit a byte.
- 23 lookup types, among them `YesNo1bit`, `GnssSystem` and
  `FusionSettingValue`. CANboat 9.1.0 also defines 48 new PGN variants, mostly
  Fusion, Furuno, Garmin, Simnet, Sleipner and Navico proprietary messages,
  generated under `full-pgns` wherever the manifest enables their PGN.
- Passive monitoring APIs (`no_std`, zero allocation, zero transmission):
  - `protocol::messages::descriptor(pgn)` and `descriptor_for(pgn, payload)` to
    resolve a static `PgnDescriptor` at runtime, including multi-variant
    proprietary PGNs with the same discriminators and order as `from_payload`.
  - `Availability` (`Available`, `NotAvailable`, `OutOfRange`, `Reserved`),
    `FieldDescriptor::availability(raw)` comparing against the exact per-field
    CANboat sentinels (`UnknownValue`, `OutOfRangeValue`, `ReservedValue`, plus
    `MMSI == 0`), and `infra::codec::engine::string_fix_trimmed` for fixed-width
    ASCII fields.
  - `infra::codec::engine::for_each_field` and `FieldReading`, visiting every
    non-reserved field of a payload (repeating groups and `MinLength` padding
    included) and exposing both the scaled `PgnValue` and the raw wire integer.
  - `protocol::lookups::lookup_name` and `lookup_name_indirect`, returning the
    original CANboat labels for the lookups referenced by the active manifest.
  - Runnable example `monitor` (`cargo run --example monitor --features std`).
- PGN 127233, Man Overboard Notification, under `full-pgns`: `Pgn127233`. It was
  listed as unsupported only because of its multi-line explanation.
- `FastPacketAssembler` takes the size of its session pool as a const
  parameter, `FastPacketAssembler<const SESSIONS: usize = 4>`, built with
  `FastPacketAssembler::<8>::with_pool(table)`. `new()`, `with_pgns()` and
  `Default` keep the pool of 4, so existing code compiles unchanged. A full
  pool still refuses the next message and evicts nothing. Each session holds a
  223-byte buffer: the assembler is 1064 bytes at 4 and 2088 at 8.

### Changed
- **BREAKING**: `new()` on a PGN variant sets the fields that select it, such as
  the manufacturer code, so the bytes sent change. They held the default of
  their type: the message encoded without error, and no receiver, this crate
  included, could recognise it. 281 variants of 114 PGNs are concerned; 60416 and
  130821 are in the default manifest. One limit remains: `SimnetEvent` (130850)
  as built by `new()` still reads as `SimnetAlarm`, which CANboat tells apart
  only by a byte reserved in the former.
- **BREAKING**: `CanIdBuildError` names what it reports, and carries no data.
  `InvalidForBroadcast` becomes `MissingDestination`, `InvalidForFocusedMessage
  { pgn }` `UnexpectedDestination` (its `pgn` held the PF byte), and
  `PsFocusMessageMustBeNull` `NonZeroPduSpecific`.
- **BREAKING**: the error enums, `ClaimEvent`, `ClaimOutput` and `FieldReading`
  are `#[non_exhaustive]`, so that adding to them is no longer a breaking
  change. A `match` on the enums needs a `_` arm. The two structs can no longer
  be built outside the crate, and destructuring them needs `..`. `ClaimStatus`, `ProcessResult` and
  `RequestAction` stay exhaustive: an application has to handle every case.
- **BREAKING**: `AddressManager` only exists with `embassy` or `tokio`. Without
  a runtime nothing could drive it: use `AddressClaimEngine`.
- **BREAKING**: the type of a repeating group is named after its PGN struct:
  `LineInfo` becomes `Pgn127503LineInfo`, `PrnInfo` `Pgn129540PrnInfo` and
  `ReferenceStationTypeInfo` `Pgn129029ReferenceStationTypeInfo`. Two PGNs
  whose groups start with the same field no longer collide. Array and
  `_count` fields keep their names.
- **BREAKING**: on targets without atomic read-modify-write (riscv32imc,
  thumbv6m), a binary that builds messages to send needs a `critical-section`
  implementation, or linking fails on `_critical_section_1_0_acquire`.
  `esp-hal` provides one by default, `cortex-m` with its
  `critical-section-single-core` feature. The `embassy` runner already needed it. Decoding
  and the claim engine alone do not, and other targets do not change.
- **BREAKING**: `FieldDescriptor::resolution`, the `resolution` of generated
  lookup metadata and `scaled_value_fits_f32` use `f64` instead of `f32`. The
  Rust types of the generated fields do not change. See the matching fix below.
- **BREAKING**: `FieldDescriptor` gains `offset: Option<i32>`, and `is_signed`
  is `None` on a field that has one. The 24 AC power fields of 65006 to 65029
  are now `i64` instead of `i32` (`full-pgns` or a custom manifest). See the
  matching fix below.
- **BREAKING**: encoding a repeating group whose count exceeds its capacity
  fails with `ValueOutOfRange`, on the counter field or on the array when the
  group has none (126464, 129796, 129805). It used to announce the requested
  count and write only the groups that fit: a 129540 announcing 33 satellites
  carried 18. An all-ones counter ("not available") is sent without groups; it
  used to be followed by a full array of empty ones.
- **BREAKING**: `ClaimStatus` gains `NameConflict`; handle it in exhaustive
  matches. A pending attempt with an external duplicate NAME becomes silent,
  without sending Cannot Claim. A held address is retained and defended at most
  once per 250 ms against same-NAME claims. Same-NAME Cannot Claim frames (SA 254)
  do not trigger either behavior.
- **BREAKING**: `ClaimOutput` gains `event: Option<ClaimEvent>`; destructuring
  it now needs `..`. `ClaimRelation::OwnClaim`
  becomes `SameName` for bus traffic. Bare-metal drivers must feed known local
  echoes to `AddressClaimEngine::poll_local`, not `poll`; supervisor drivers
  must not return their own transmit echoes from `CanBus::recv`.
- Every Fast Packet frame `FastPacketBuilder` emits now has DLC 8, its unused
  bytes 0xFF. The last frame, and the single frame of a short Fast Packet PGN,
  used to carry only the bytes in use (DLC 7 for the last frame of a 26-byte
  127489). Other senders observed on a bus pad to 8, and a receiver may drop
  a shorter frame. Single-frame PGNs outside Fast Packet keep their length.
- **BREAKING**: `FieldDescriptor` gains `unknown_value: Option<i64>`,
  `out_of_range_value: Option<i64>` and `reserved_value: Option<i64>`. A
  descriptor built by hand must set them (`None` disables sentinel matching).
- **BREAKING**: a payload announcing more repetitions than the generated array
  holds is now rejected with the new
  `DeserializationError::RepetitionsExceedCapacity { array_id, count, max }`,
  by decoding and by `for_each_field`. It used to decode successfully with the
  surplus dropped: 33 `TestId`/`TestResult` pairs of 130944 came back as 32,
  and re-encoding wrote a counter of 32. The generator still caps an array at
  32 elements (`RepeatingFieldSet::max_repetitions`).
- **BREAKING**: encoding a quantized number that does not fit its field now
  fails with the new `SerializationError::ValueOutOfRange { field_id }`.
  The writer used to keep the low bits of the scaled integer, so
  `Pgn130306.wind_speed = 700.0` went out as 44.64 m/s, `-1.0` as 654.36 m/s,
  and NaN as 0. Rejected: NaN and infinities, a negative value for an unsigned
  field, a value past the field's width (both once rounded to the resolution:
  -0.001 m/s at 0.01 is 0), for fields that carry a resolution
  (`Number`, `Date`, `Time`, `Mmsi` and `Duration`, signed or not). Nothing is
  saturated. The largest and smallest raw values, including the "not available"
  sentinels, are still accepted, and so is NaN in an IEEE-754 `FLOAT` field,
  which is how that type says "no data".
- **BREAKING**: the same check now covers integer fields without a resolution
  (`Number`, `Lookup`, `BitLookup`, `IndirectLookup`, `Pgn`, `IsoName`, `Date`,
  `Time`, `Mmsi`, `Duration` and a sub-byte `Binary`): `ValueOutOfRange` for a
  value past the field's width or sign. The writer used to keep only the low
  bits, so 158 in a 4-bit field went out as 14 and a unique number of
  0x200000 in the 21-bit field of 60928 as 0. Every raw the field holds is
  still written, sentinels included; a negative value for an unsigned field was
  already refused as a `DataTypeMismatch`.
- **BREAKING**: an unsigned 24-bit field with a resolution that is not a power
  of two is now an `f64` instead of an `f32`. An `f32` cannot tell the top raw
  values of a 24-bit range apart: 130316 `Temperature` re-encoded the "not
  available" raw `FF FF FF` as `FF FF FE`, and 191,890 of the 16.7 million raws
  came back one unit off (all of them from `F9 FF FF` up). A gateway forwarding
  that PGN changed the value it relayed. Fields concerned, all `full-pgns`
  only: `Pgn130316::temperature` and `Pgn65287MaretronTripVolume::trip_volume`.
  A power-of-two resolution keeps the `f32`: the product is exact, as for
  `Pgn129541::root_of_semi_major_axis` (2^-11). The default manifest has no
  24-bit scaled field. Signed 24-bit fields and every narrower one stay `f32`:
  their raw is at most 2^23 and survives. `PgnValue::F64` replaces
  `PgnValue::F32` for these fields in `FieldAccess`. Past 53 bits an `f64` has
  the same limit (see the 64-bit latitude and longitude of 129029).
- **BREAKING**: `FastPacketAssembler::process_frame` now takes `now_ms: u64`
  instead of `u32`, matching `Clock::now_ms` and `AddressClaimEngine::poll`.
- **BREAKING**: `FastPacketAssembler::process_frame(now_ms, id: CanId, data: &[u8])`
  replaces `(now_ms, pgn, source_address, &[u8; 8])`. The PGN and the source
  address come from the identifier, and `data` holds the bytes the frame
  carries (`&frame.data[..frame.len]`), not an eight-byte buffer: the DLC used
  to vanish before the assembler, so callers padded a short frame with `0xFF`
  or zeros and a first frame of DLC 2 announcing ten bytes, then a
  continuation of DLC 1, came out as a complete ten-byte message of padding.
  A first frame must now carry `2 + min(size, 6)` bytes and a continuation
  `1 + min(remaining, 7)`; a shorter frame is refused, and a last frame of DLC
  below 8 that holds exactly what is left is accepted. A frame of no bytes or
  of more than eight is refused. Do not pad any more.
- **BREAKING**: the counters follow. `rejected_frames` also counts a first
  frame shorter than it announces and a frame of 0 or more than 8 bytes;
  `lost_fragments` also counts a continuation shorter than what the message
  still needs, which drops its session like an out-of-sequence one.
- **BREAKING**: the destination joins the session key of `FastPacketAssembler`:
  `(source, PGN, destination, sequence ID)`. A source sending an addressed PGN
  (126208, 126464, 126720) to two devices at once, with the same sequence ID,
  used to have the two messages share one session, so one restarted the other
  and at best a message was lost. `CompletedMessage` gains
  `destination: Option<u8>`, `Some(address)` for a PDU1 PGN (the address of the
  identifier, `Some(255)` for the global address) and `None` for a PDU2 PGN.
  `None` and `Some(255)` both mean "for everybody". `CompletedMessage` is now
  `#[non_exhaustive]`: only the assembler builds it, so match it with `..`.
- `FastPacketAssembler` takes the continuations of a message in any order. The
  first frame opens the session; each continuation is stored at its own offset
  (`6 + 7 * (index - 1)`) and the message completes when every frame of it is
  in, tracked by a 32-bit mask (223 bytes is 32 frames at most). Until now a
  continuation that skipped ahead reset the session and the message was lost.
  A frame that never comes shows as `expired_sessions` once the 500 ms timeout
  has passed. A repeated continuation index, or one past the frames the first
  frame announced, drops the session and counts as a `lost_fragments`: that
  counter no longer includes a continuation that merely skips ahead. A first
  frame with the key of an open session still restarts it. A continuation
  arriving before its first frame is still ignored.
- **BREAKING**: `canboat.json` is CANboat v9.1.0. Every generated type follows
  it; the entries below are the ones a caller is likely to hit.
- **BREAKING**: one-bit yes/no fields use `YesNo1bit` instead of `YesNo`. In
  the default manifest: `Pgn60928::arbitrary_address_capable`, and
  `integrated_display`, `dsc` and `can_handle_msg22` of `Pgn129039`.
  `full-pgns` adds fields of 126983, 128520, 129041, 129801 and 65314. The
  variants are the same (`No`, `Yes`, `Unrecognized`), so replacing the type
  name is enough. `YesNo` remains for the wider fields.
- **BREAKING**: `ManufacturerCode` drops legal suffixes and fixes upstream
  typos. 84 variants are renamed or removed: `ArksEnterprisesInc` becomes
  `ArksEnterprises`, `HondaMotorCompanyLtd` becomes `HondaMotor`, `Nobletec`
  becomes `Nobeltec`, `BavariaYacts` becomes `BavariaYachts`.
- **Behaviour change.** Two `ManufacturerCode` variants keep their name but not
  their value, so code naming them still compiles and now emits another code.
  `BepMarine` goes from 116 to 295 and `HumminbirdMarineElectronics` from 467
  to 476: CANboat folded the duplicate entries `BepMarine2` and
  `HumminbirdMarineElectronics2` into them. Codes 116, 175, 200, 225, 250,
  311, 467 and 645 are no longer named and decode as `Unrecognized`.
- **BREAKING**: in PGN 129540, `reserved11` of the satellite type becomes
  `gnss_system: GnssSystem`. The four bits CANboat called reserved now name the
  constellation the satellite belongs to.
- **BREAKING**: PGN 129039 and 129794 gain a trailing `sequence_id: u8`. 129039
  keeps its 27 bytes: its 15-bit trailing reserved field was 7 reserved bits
  followed by that byte. 129794 grows from 75 to 76 bytes. Its 75-byte form
  still decodes through `MinLength`, with `sequence_id` reading 0xFF.
- **BREAKING**: `ClaimFault` gains `DuplicateName`, returned when two
  Controller Applications of one node share a NAME. An exhaustive `match` must
  handle it.
- **BREAKING**: `PgnDescriptor` gains `min_length: Option<u16>`. A descriptor
  built by hand must set it; `None` keeps the previous behaviour.
- **BREAKING**: lookup variants renamed after upstream typo fixes.
  `CzoneAlarmType::ShuntMistmatch` becomes `ShuntMismatch`,
  `NavicoDataType::GeoidalSeperation` becomes `GeoidalSeparation`, and
  `Seatalk1Command::DeviceIndentification` becomes `DeviceIdentification`.
  `FusionMessageId` fixes `DabUpdtateCommand`, `SetLowPassFiler` and
  `ScanMultirooomDevices`, and drops the `Fapi` prefix of four variants.
  `BandgKeyValue::PitchAngle` gives way to `YawRate` and `PitchRate`.
  `SimnetBacklightLevel` loses `DayMode` and `NightMode`.
- **Behaviour change.** Three `FusionSetting` variants change value:
  `MaxVolumeStart` goes from 75 to 76, `BtAutoConnect` from 76 to 77 and
  `NullSetting` from 77 to 1000.
- `EntertainmentPlayStatus` is `repr(u8)`, down from `u16`, and its
  `Unrecognized` variant holds a `u8`. CANboat lowered its `MaxValue` from
  65535 to 255, the width of the field carrying it.
- **Behaviour change.** PGN 127751 (DC Voltage/Current) is single frame, no
  longer Fast Packet. It leaves `FAST_PACKET_PGNS_ALL`, which drops from 182 to
  181 entries, so an assembler built on that table no longer reassembles it.
  The default manifest does not contain it.
- `full-pgns` layouts corrected upstream. 129793 grows from 24 to 27 bytes.
  The Simnet 130850 command variants all declare 12 bytes, instead of 11 or 14.
  Airmar 130944 becomes a repeating group of test results. Furuno 130842 names
  its roll, pitch and yaw rates. The reactive power of 65006 and 65009 becomes
  signed. Garmin 126720 variants type their message identifiers as lookups.
- `NOTICE` names the bundled database: schema 2.8.0, CANboat v9.1.0.
- **BREAKING (build)**: a manifest that cannot be honoured now fails the build
  instead of compiling with fewer PGNs. A manifest without 60928 stopped on an
  `unresolved import` of `Pgn60928` that never mentioned the manifest, and the
  `README` example was one of them. A manifest id that is unknown to CANboat or
  refused by the generator (e.g. 129792) was only a `cargo:warning`. A
  polymorphic PGN with only some variants refused (126208, 130820) stopped in
  rustc on a missing type. Both are now named by the build script. Six PGNs the
  generator accepts still fail in rustc: 65288, 65289, 129808, 130573, 130584
  and 130818. A non-UTF-8 `KORRI_N2K_MANIFEST_PATH` is no longer ignored.
- **BREAKING (build)**: a `KORRI_N2K_MANIFEST_PATH` that points to a missing
  file now fails the build, naming the path, instead of falling back to the
  default manifest with a warning. The variable set but empty fails too: unset
  it to get the default manifest.

### Fixed
- A 64-bit field without data read as `Available`, CANboat publishing no sentinel
  at this width: a receiver without a fix gave an altitude of 9.2e12 m (129029).
  The latitude, longitude and altitude of 129029 and the ISO NAME fields now
  have theirs. Only `availability` and `for_each_field` change: the typed field
  still holds the number. Unsigned 64-bit numbers (126987, 126988, 130833) stay
  `Available` whatever their value, for want of a reliable rule.
- Build script errors print their message instead of the `Debug` form of an
  internal type.
- The `quickstart` example decoded 51.92 m where it announced 5.2 m.
- On targets without atomic read-modify-write, such as the ESP32-C3,
  `FastPacketBuilder::new()` updated its sequence counter in an unsynchronised
  `static mut`. A message built in an interrupt could take the identifier of the
  one it preempted, and a receiver could mix the two if they shared a PGN and a
  source. Tasks of a single executor were not affected. The crate now forbids
  `unsafe` code.
- CANboat's `Offset` was ignored, on 33 fields of 17 PGNs outside the default
  manifest: AC power and power factor (65006 to 65029), and the Peukert
  exponent of 127513. A raw 2000001000 read as 2000001000 W instead of 1000 W,
  raws from 2^31 up read as negative, and `Pgn65007::new()` sent a raw 0, which
  means -2 GW. `new()` now sends 0 W, and 1.0 for the Peukert exponent, whose
  range starts there.
- Scaled values carried the error of an `f32` resolution: writing latitude 90
  in 129025 sent 899999989 instead of 900000000, and reading 900000000 gave
  90.00000105, about 12 cm off (23 cm at longitude 180). Round trips hid it,
  the error being the same both ways. Values held in `f32` fields may move by
  one unit in the last place.
- The Embassy and Tokio address runners handle incoming frames, including ISO
  Requests and competing claims, between Fast Packet fragments. One application
  send is active per bus. The timer targets a nominal 2 ms from successful
  driver send to the next fragment submission. An interrupted wait keeps a
  rounded target based on the same acceptance. The actual gap depends on timer
  resolution and does not guarantee spacing on the wire. After eight external
  frames, a due fragment takes priority except at an address-claim deadline.
  Once the runner processes loss of the sending address, it discards the
  remaining fragments even if that address is later reacquired. An in-flight
  send can still delay reception; frames already accepted by the driver
  cannot be recalled.
- The first Address Claim and each Cannot Claim now wait 0–153 ms (0.6 ms
  times a NAME-seeded pseudo-random byte, rounded up). When the wait is
  nonzero, the engine returns `wake_at_ms` instead of an immediate `tx`.
  A same-NAME claim can stop the first attempt before it is handed to the
  driver; different NAMEs arbitrate only after the send is acknowledged.
  Defences and ordinary reclaims are immediate, including claims on retry.
  The 250 ms arbitration window and the Cannot Claim retry timer still
  start at `tx_sent`, which the manager calls after `CanBus::send` succeeds
  (driver acceptance, not necessarily physical transmission). Cannot Claim
  requests share a pending response; the retry deadline stays fixed, and a
  due retry or an accepted Commanded Address supersedes a Cannot Claim that
  has not been handed to the driver.
- Address arbitration and network discovery ignore Address Claim frames
  (PGN 60928) sent to a non-global destination. ISO Requests (PGN 59904)
  for Address Claim directed to the local address still get a global response.
- `FastPacketAssembler` drops an open session when a first frame identifies
  the same key but is truncated or announces an impossible size (0 or more
  than 223 bytes). The frame counts as rejected and delivers nothing, so later
  continuations cannot complete a message with bytes from both transmissions.
  Other sessions are unchanged.
- `FastPacketAssembler`: a message of six bytes or less now drops the open
  session of the same key (source, PGN, destination, sequence ID). The short
  message was delivered at once and left the long one open, so its old
  continuations still completed it after its replacement and its slot stayed
  taken until the timeout, which a pool of one turned into a refused message.
  The short message still takes no slot and is accepted with the pool full.
- The generator treated CANboat's `Fallback` entries as real messages. A
  fallback is a catch-all for a whole PGN range and takes the number of the
  first PGN of that range, so 59392 (ISO Acknowledgement) was generated twice
  and a manifest listing 59392 did not compile. A fallback is now skipped when
  a real entry has the same number, and kept when it is alone (61440, 126976).
- Changing `KORRI_N2K_MANIFEST_PATH` did not invalidate the generated code: the
  build kept the code of the previous manifest. The build script now reruns
  when the variable changes.
- Five PGNs of the default manifest rejected the shorter payload of a device
  built against their earlier layout: 126996, 129038, 129039, 129809 and
  129810. The message failed with `InvalidDataLength` and was lost whole. They
  now decode through `MinLength`.
- Simnet 130850 decodes every message of the replay capture. Four of its ten
  failed against the 14-byte length CANboat 7.1.0 declared, while the autopilot
  sends 12.
- A signed `DURATION` field was read as unsigned, so a negative value came back
  huge: UTC-5 in `Pgn129033.local_offset` (raw `D4 FE`) decoded as 3914160 s
  instead of -18000 s. Encoding was already right. The 24 signed `DURATION`
  fields are all outside the default manifest (`full-pgns` or a custom one).
- A Fast Packet PGN whose payload fits in 8 bytes was sent as a bare CAN frame,
  without the sequence and length header, so every receiver misread it: PGN
  129540 (GNSS Satellites in View) with no satellite is 3 bytes. Framing now
  follows the PGN: any Fast Packet PGN, whatever its length, goes out as Fast
  Packet frames, and any other payload over 8 bytes still does. The inter-frame
  delay follows the frame count instead of the payload length. No receiver has
  seen these frames yet, so interoperability is not proven.
- `FrameIterator` returned the same identifier error on every call: a
  destination-specific PGN built without a destination yielded `Err` forever,
  so a loop that skips errors never ended. It now yields the error once, then
  `None`.
- Network discovery keeps one address per NAME and the lowest NAME at each
  address. A move to an address with a higher-priority NAME removes the moving
  NAME's old entry without recording the losing claim. Cannot Claim (source
  254) removes only the matching NAME; no source above 251 is listed. These
  updates still work with a full buffer, without evicting an unrelated entry
  to make room for a new one.
- `SendRawFrame` accepted a `CanFrame` whose `len` exceeded its 8 data bytes,
  and a driver slicing `data[..len]` would panic and end the runner. The
  supervisor now drops such a frame, as it already does for a `SendPayload`
  with a bad length.
- The generator copied CANboat's multi-line `Explanation` into a single `///`
  line, so every following line was bare text and the generated code did not
  compile: 127233 (Man Overboard Notification) failed that way with a custom
  manifest. Each line now gets its own `///`, and the descriptor `description`
  and field `name` strings are escaped. The generated code of the default,
  `full-pgns` and `{60928, 129033}` builds differs only by the two blank lines
  that followed the doc of 65332.
- A Fast Packet first frame repeated by its sender (same source, PGN and
  sequence ID) opened a second session slot instead of restarting the first.
  The continuations then matched the stale slot, were dropped as out of
  sequence, and the message was lost. The first frame now restarts the session.
  Messages of one PGN from one source with different sequence IDs still get
  one slot each. The destination is not part of the key, and messages a source
  aborts under different sequence IDs each hold a slot for 500 ms.
- The dispatch enum of a multi-variant PGN (e.g. `Pgn130944`) did not forward
  the four repeating-group methods of `FieldAccess`, so `repetitive_count` and
  its siblings answered `None` on the enum while the variant held the data.
  Every enum now delegates them, as it already did `field` and `field_mut`.
- A payload that stopped inside a fixed-size string was accepted, whatever the
  string: 129044 (Datum) decoded from 16 to 19 bytes with `ReferenceDatum`
  half missing. Only the text of 130821 and 130856, which reserve about 230
  bytes and are sent shorter, may stop early now, and only as the last field of
  the PGN; any other `STRING_FIX` must be complete. Under `full-pgns` this
  also applies to the trailing strings of 129045, 130817, 130833 and 130842.
- `for_each_field` reported two kinds of absent value as `Available`: a NaN
  `FLOAT` (the `Salinity` of 130321) and a variable string without text, an
  empty LAU (`02 01`, or the older `00`) or an empty LZ. Both are now
  `NotAvailable`; the value and its bytes are still handed over unchanged.
- `PgnBytes::len` is public, and a value past the 230-byte buffer made
  encoding panic, or overflow in a debug build for `usize::MAX`, instead of
  returning an error: 231 bytes in a LAU string of 126998 or a LZ string of
  126720. Encoding a string field now fails with `SerializationError::InvalidData`,
  and `PgnBytes::as_slice` and `as_mut_slice` clamp to the buffer. The
  generated types and the receive path never produce such a length.
- An empty `STRING_LAU` was written as a single `00` byte, so a default
  `Pgn126998::new()` went out as `00 00 00`. CANboat describes an empty string
  as length 2 and encoding 1 (ASCII): it is now written `02 01`, three times
  for 126998. Reading is unchanged and still takes a lone `00` as empty, so a
  payload that held one is re-encoded `02 01`.
- A `STRING_LZ` was written without its terminating zero, and a received one
  left that zero unread. CANboat defines the string as a length byte, the text
  and a zero the length does not count: it is now written and consumed, and a
  sender that omits it is still read. Among the generated PGNs only 126720
  (Fusion Set Zone Name, Set Device Name) and 130847 use it, all `full-pgns`.
  The 130847 seen on real buses omit that terminal: they are still read, but
  writing one back adds a byte.
- The generated repeating-group accessors (`repetitive_field`,
  `repetitive_field_mut`) trusted the counter field, which is public and can be
  set to 255 through `field_mut`, so reading or writing index 32 of
  `Pgn129029.reference_station_types` panicked instead of returning `None`.
  They now stop at the array's capacity as well as at the counter.
- `CanIdBuilder::build` accepted a PGN above `0x3FFFF` and a priority above 7
  set through the public fields, and returned an identifier for another PGN
  (`0x40000 | 129029` came out as 129029) or with the priority overflowing
  into the top bits. It now returns `CanIdBuildError::InvalidData`. The
  `with_priority` setter still masks to 3 bits.
- `PgnSender::send_pgn` sliced its 223-byte buffer with the length a codec
  reported, so a third-party `PgnData` returning more panicked. It now returns
  `SendPgnError::Serialization` before any frame goes out. The generated types
  cannot do this.
- An empty payload made `FastPacketBuilder` end its iterator before looking at
  anything, so `send_pgn` and the address manager returned `Ok` having sent
  nothing. The iterator now yields `CanIdBuildError::EmptyPayload` once, then
  ends, and both send loops report it.
- A field declared after a repeating group was read, written and visited
  before it, so the codec disagreed with the wire layout. 130571 (Library Data
  Group, `full-pgns`) is the only generated PGN with one: its `Artist` string
  follows the `IdType`/`Id`/`Name` group. A group is now handled where it
  starts in the descriptor, by decoding, encoding and `for_each_field`.

### Removed
- **BREAKING (build)**: the `build-download` feature, and the download of
  `canboat.json` by the build script. The database ships with the crate; if it
  is missing, the build fails and names the path.
- **BREAKING**: the field holding the raw counter of a repeating group, such as
  `number_of_lines` of 127503, `reference_stations` of 129029 and
  `sats_in_view` of 129540. Encoding ignored it: setting it alone sent a
  message without its group. Set the `_count` field of the group instead (`lines_count`), up to
  the capacity of its array. `field("NumberOfLines")` still reads the counter.
- **BREAKING**: `CanIdBuilder::destination` and `priority`, duplicates of
  `to_destination` and `with_priority`.
- **BREAKING**: error variants nothing ever returned:
  `CanIdBuildError::InvalidDestination`, `SerializationError::BufferTooSmall`
  and `RepeatitiveError`, `DeserializationError::CodecError`, `NotImplemented`,
  `MissingIndirectLookupRef` and `DependencyFieldNotFound`, and
  `ClaimFault::Extraction`, with its conversion from `ExtractionError`.
- **BREAKING**: `ExtractionError`, which no public function returned.
- **BREAKING**: `AddressManager::send_pgn`, `send_payload` and
  `claimed_address`, and `SendPgnError::NotClaimed`. They could never succeed:
  only the runner completes a claim, and it owns the manager. Use
  `AddressHandle`. `AddressManager::recv_until` is no longer public: it read
  the bus in place of the claim engine.
- **BREAKING**: `request_network_discovery`. It read the bus in place of the
  claim engine for 300 ms, so a competing claim received meanwhile was neither
  defended against nor obeyed. Migration: feed `AddressRequester` from
  `AddressFrames` and queue its request with `AddressHandle::send_raw_frame`.
  Without a runtime, give each frame to both engines.
  The `network_discovering` module documentation has the complete loop and
  lists what a catalogue does not prove.
- **BREAKING**: `ClaimError`, which only that function returned.
- **BREAKING**: the `AirmarFilter`, `FusionSiriusAlert` and `Seatalk1Att`
  lookup types, dropped by CANboat.
- **BREAKING**: `Pgn126720MaretronSlaveResponse` and `Pgn130817NavicoUnknown`,
  and the matching variants of their dispatch enums. Both were `full-pgns`
  only.
- **BREAKING**: `Pgn1267200x1Ef00ManufacturerProprietaryFastPacketAddressed`,
  the struct generated from CANboat's 126720 fallback. No dispatch enum
  referenced it. `full-pgns` only. A custom manifest listing 65280, 61184,
  126208 or 130816 loses the struct of that PGN's fallback too, e.g.
  `Pgn652800xff000XffffManufacturerProprietarySingleFrameNonAddressed`.

### Internal
- Dead generator code removed: `derive_struct_name_from_counter` and its test,
  `set_lookup_bit_map` with the unused `lookup_bit_map` parameters it fed,
  `_FORBIDEN_PGN`, and a commented-out copy of `map_type`. The generated code is
  unchanged. The `reason` of eleven `unsupported` entries of
  `pgn_manifest.full.json` was wrong. They compile alone (127233 since the
  multi-line fix), and the nine still listed then are now supported.
- CI runs `cargo test --features full-pgns` and checks the build with a minimal
  custom manifest (60928 only). Neither was built before.
- CI/HIL: the CI commands live in a `justfile` (`just ci`) that `ci.yml` calls,
  and `hil/` holds a local hardware bench (`just hil`, `just check`): an STM32G431
  and `can0`, two Fast Packet scenarios, a byte-level oracle. Not part of the
  published crate. See `hil/README.md`.
- `tests/codec_round_trip.rs` fails when a PGN never decodes. The fixed-point
  helper used to skip a payload the decoder refused, so a decoder refusing
  everything passed. It now counts decoded payloads per PGN, looks for
  proprietary variants by sweeping the manufacturer code, and only three PGNs
  with a repeating group but no counter (126464, 129796, 129805) may stay
  undecoded, which a separate test pins. Before this, about 140 `full-pgns`
  PGNs went through the check without a single payload decoded.
- `tests/replay_real_capture.rs` requires zero decode failures. The exception
  it kept for 130850 has no reason left.
- `tests/test_min_length.rs` pins the three cases of 129794: 76 bytes read the
  trailing field, 75 bytes read it as 0xFF, 74 bytes are rejected.
- `tests/test_indirect_lookup_32bit.rs` round-trips a 32-bit indirect value
  above 255 through 126720, which the low-byte encoder used to truncate.
- The generator reads the `MaxValue` of an indirect lookup as `u32`.
  `FUSION_SETTING_VALUE` declares 4294967295, and the `u8` it was read into
  skipped the whole lookup with a mere build warning.

## [0.7.1] - 2026-09-23

### Added
- `AddressHandle::claim_status()`, exposing `Claiming(address)`,
  `Claimed(address)`, and `CannotClaim` without changing the existing
  `claimed_address()` contract.

## [0.7.0] - 2026-08-06

This cycle turns address management into an I/O-free engine driven by a runner.
The engine takes a clock reading and an optional frame, and returns an action.

### Added
- `AddressClaimEngine`, the synchronous claim engine. It handles the initial
  claim, NAME arbitration, defence, loss and reclaim, and Cannot Claim.
- `AddressClaimEngine::poll(now_ms, rx)`, the single entry point. It never
  sleeps and never reads the bus, so it can be tested and replayed without a
  runtime.
- `ClaimOutput`, what one `poll` decided along three independent axes. `tx` is
  the frame to emit, `status` the state reached, `wake_at_ms` the absolute
  deadline. None of them folds into another. A defence frame handed back on the
  very poll that acquires the address is no longer lost.
- `ClaimStatus`, the state the caller sees: `Claiming(addr)`, `Claimed(addr)`
  or `CannotClaim`. `ClaimStatus::claimed_address()` returns the address only
  once it is held. `Claiming` is not yours yet.
- `AddressClaimEngine::claimed_address() -> Option<u8>`. `None` replaces the
  address 254 that used to stand for "no address".
- Incoming ISO Request (PGN 59904 asking for 60928) is now answered. A node
  holding an address answers with its claim. A node that exhausted its strategy
  answers with a Cannot Claim, as J1939-81 requires. A node that has not started
  yet opens its campaign, and the claim it emits is the answer.
- `AddressHandle::send_command` under `embassy`. Only `tokio` had it.
- `classify_claim` and `ClaimRelation`, turning a received frame into one of
  five relations. A claim with source address 254 never becomes a local
  conflict.
- `AddressRequester`, the same I/O-free shape for network discovery, now
  reachable: its module was private.
- `ClaimedAddress` and `AddressHandle::claimed_address()`. Best effort: it
  reports what the engine holds now, and a later conflict can still take the
  address away.
- `SendPgnError::NotClaimed`. Emitting before an address is acquired now
  returns this instead of a silent `Ok(())`.
- `ClaimFault`, for claim failures decided from frame content alone.
- `AddressHandleError::RunnerGone`, returned when the runner is no longer there
  to execute a queued command.
- `FastPacketBuilder::with_priority`, setting the priority of a built frame.
- Three runnable examples, `address_claim`, `fast_packet_rx` and
  `blocking_claim`, all run by CI. The last one drives the engine from a plain
  loop, with no runtime, no timer trait and no `CanBus` implementation.

### Changed
- **BREAKING**: the `managment` module is spelled `management`. Replace
  `protocol::managment::` with `protocol::management::` in your imports; nothing
  else moves.
- **BREAKING**: `ClaimError<E>` splits in two, the bus-free faults moving to
  `ClaimFault`. Migration: `ClaimError::InconsistentStrategy` becomes
  `ClaimError::Fault(ClaimFault::InconsistentStrategy)`, and likewise for
  `RequestAddressClaimErr` and `Extraction`.
- **BREAKING**: `AddressManager::new` is no longer `async` and returns
  `Result<Self, ClaimFault>`. It only validates that the NAME and the strategy
  agree; the claim now happens under the runner.
- **BREAKING**: `AddressManager::current_address` becomes `claimed_address` and
  returns `Option<u8>`.
- **BREAKING**: the runner owns the single `select`. Each round polls the engine
  synchronously, publishes the status, emits `tx` if there is one, then waits on
  the bus, the command channel and `wake_at_ms` at once. No state transition can
  be cancelled halfway, and an emission is never skipped because the status said
  the machine had moved on.
- `Clock::now_ms` states its contract: monotonic, free of wall-clock steps, and
  wrap-free for the life of the engine. Deadlines are built with
  `saturating_add`, so a reading near `u64::MAX` pins them instead of
  overflowing.
- **BREAKING**: `AddressService::claim` becomes `AddressService::with_name` and
  is no longer `async`. It has nothing left to wait for.
- **BREAKING**: `SupervisorCommand::SendFrame` becomes `SendRawFrame` and is now
  guarded. A frame whose source address is not the claimed one is refused.
- **BREAKING**: a refused command no longer stops the runner. Only a bus failure
  does. A rejected command is dropped, and says so only under `defmt`.
- **BREAKING**: `AddressSupervisorRunError` keeps `Receive(E)` and `Send(E)`.
  Bus errors reach the caller unwrapped.
- **BREAKING**: `default = []`. Pick `embassy` or `tokio` explicitly; neither is
  enabled by default. docs.rs builds with `embassy`.
- **BREAKING**: `IsoName` replaces `u64` wherever a NAME is stored or compared.
  `u64` remains the wire format only.
- Incoming frames now reach the application unfiltered, PGN 60928 included, so
  network discovery can see claim traffic too.
- `TokioTimer::now_ms` returns `u64` instead of a `tokio::time::Instant`, and
  `TokioTimer::new` is public.
- Claim delays moved to `constants::iso_delay`. `CANNOT_CLAIM_RETRY_DELAY_MS` is
  a tuning knob, not a protocol constant.
- The README is rebuilt around use cases. Its self-contained snippets run as
  doctests, and the examples are built and run by CI.

### Fixed
- The application channel could stall address management. The runner forwarded
  each frame with an awaiting send, so a full channel delayed the action the
  engine had just decided. A lost conflict could move the internal state without
  the new claim ever reaching the bus. Forwarding is now non-blocking and drops
  instead.
- `AddressHandle::claimed_address` kept reporting an address after the runner
  had stopped. Nothing defends that address any more, so the reading invited the
  application to emit from an address it no longer held. `AddressRunner` now
  clears it on `Drop`, which also covers a cancelled task.
- `SupervisorCommand::SendPayload` panicked on an out-of-range `len`. The field
  is public and the caller owns the channel under embassy; it is now validated.
- Network discovery sent its ISO Request with source address 255. That is the
  broadcast destination, never a valid source; `AddressRequester::new` now takes
  the address the node holds.
- A claim campaign could stall forever. In `Claiming`, any harmless frame
  arriving on the deadline returned `Wait(0)` and the deadline was never
  reached again.
- `Cannot Claim` is no longer terminal. A single-address node that lost its only
  address stayed dead until reboot, although the conflict is usually transient.
- `AddressRequester` used a relative deadline, which never expired.

### Removed
- **BREAKING**: `claim_address()`. It returned `Ok(254)` on Cannot Claim, which
  no longer means anything now that the state retries. Drive the runner instead.
- **BREAKING**: `AddressManager::handle_frame`, `recv`, `defend` and `reclaim`.
  The manager no longer duplicates the claim rules; the engine owns them.
- **BREAKING**: the `ToPayload` and `FromPayload` traits. Nothing referenced
  them; the codec goes through `PgnData`.
- **BREAKING**: `ClaimFault::NoAddressAvailable`, `UnvailableName` and
  `BuildErr`. An exhausted iterator yields Cannot Claim, and nothing constructed
  the other two.
- **BREAKING**: the `CanBusBlocking` trait. It had no implementor and no caller,
  and its unbounded `recv()` would hang a claim on a quiet bus. See the
  `blocking_claim` example for the shape a blocking driver actually needs.
- `ClaimError::NetworkConflict`, `CanBusError`, `InvalidIncomingFrame` and
  `InvalidDataLen`. None was ever constructed, and the last two duplicated
  `ExtractionError`.

## [0.6.0] - 2026-07-26
### Added
- `FAST_PACKET_PGNS` and `FAST_PACKET_PGNS_ALL`, generated from canboat by the
  build script and re-exported from `protocol::transport::fast_packet`. The first
  holds the Fast Packet PGNs of the active manifest, the second every one canboat
  declares (182), regardless of the manifest. Both are `const`, so the linker drops
  the one a binary does not reference.
- `FastPacketAssembler::with_pgns`, building an assembler over a caller-supplied
  table, and `handles`, asking whether it treats a PGN as Fast Packet.
- `FastPacketAssembler::unknown_pgn`, counting frames whose PGN is absent from the
  assembler's table. Kept apart from `rejected_frames`, which stays reserved for a
  first frame announcing a size no Fast Packet can carry.

### Changed
- **Behaviour change.** `FastPacketAssembler::process_frame` now ignores any PGN
  outside its table instead of opening a session for it. On a live bus, ordinary
  single-frame PGNs such as 127250 at 10 Hz match the first-fragment pattern and
  used to starve the four-slot session pool.

  A proprietary PGN absent from canboat, or a Fast Packet PGN absent from the
  manifest, is therefore no longer reassembled by `new()`. Migrate with
  `FastPacketAssembler::with_pgns(FAST_PACKET_PGNS_ALL)`, or your own sorted table
  for proprietary PGNs. Note that `full-pgns` is not a substitute: its manifest
  lists 152 of the 182 Fast Packet PGNs canboat knows, so a gateway needs
  `with_pgns` whatever its features. On a 420k-frame backbone capture the full
  table reassembles 24738 messages against 20631 for the manifest one, the
  difference being 126208, 130822, 130824, 130845 and 130846.

  Callers that also decode single-frame PGNs must branch on `handles` before the
  call. `ProcessResult::Ignored` cannot distinguish a single-frame message from a
  lost fragment, and never could.

  Released as 0.6.0 rather than a patch: no signature breaks, but frames 0.5
  accepted are now dropped.

### Fixed
- `FastPacketAssembler` refused Fast Packet messages shorter than eight bytes.
  The lower bound was ours: neither `ttlappalainen/NMEA2000` nor
  `akeamc/nmea2000` sets one, and canboat declares such messages (130817 is seven
  bytes, 130824 announces two). Two changes:
  - the accepted range is now `1..=MAX_FAST_PACKET_PAYLOAD` instead of `8..=`;
  - a payload of six bytes or less rides entirely in the first frame, so
    `process_frame` now returns `MessageComplete` on that frame instead of waiting
    for a continuation that never comes. It takes no session slot.

  `rejected_frames` therefore only counts a size of zero or one above the buffer.
  On the same 420k-frame capture, Fast Packet reassembly goes from 23090 messages
  out of 24738 announced to 24738 out of 24738, with every diagnostic counter at
  zero.
- The cross-compilation CI jobs. `rust-toolchain.toml` pinned `stable`, and a
  rustup directory override wins over the `rustup default` the workflow sets: the
  targets were installed for 1.96.0 while cargo built on stable, which had none.
  The file is now the single source of truth and declares the targets itself.

### Docs
- The README's Fast Packet section now branches on `handles` before calling
  `process_frame`, so the single-frame path is visible, and it shows the gateway
  setup with `with_pgns(FAST_PACKET_PGNS_ALL)`. A new entry under Limits states
  that the assembler only covers the PGNs in its table.
- Corrected the README's figures for the generated code, and dropped the build
  cost of `full-pgns` as a decision criterion.
  
### Removed
- `embassy-time`: removed unused dep. 

## [0.5.0] - 2026-07-23
### Added
- `PgnValue::kind()`, returning the variant name as a `&'static str`. It lets an
  error report which type was found without copying the value itself.
- `BitReader::seek()`, moving the cursor to an absolute bit position. The
  generated polymorphic dispatch reads discriminator fields out of order.
- `tests/robustness_fuzz.rs` and `tests/codec_round_trip.rs`. The first asserts
  that no payload — truncated, oversized or random — can abort the decoder, on
  every PGN of the manifest, plus the bit cursor and the Fast Packet assembler.
  The second asserts that decode/encode/decode is a fixed point, that latitude
  survives its full range bit-exact, and that CAN identifiers round-trip over the
  whole PGN space.
- `tests/replay_real_capture.rs`, replaying a real NMEA 2000 backbone through the
  whole stack: CAN identifier, Fast Packet reassembly, then decoding. It runs on
  `tests/fixtures/backbone_sample.bin`, 43 KB covering 63 PGNs, taken from a live
  bus and anonymised — positions, MMSIs and names replaced, every structural byte
  preserved. `KORRI_N2K_CAPTURE` points it at a full recording instead.
- `BitReader::bit_cursor()` and `bits_remaining()`, so the engine can size a field
  against what the frame actually holds.

### Changed
- **BREAKING** — generated lookup enums carry an `Unrecognized(repr)` variant and
  no longer use explicit discriminants. `From<repr>` replaces the fallible
  conversion; `try_from` still resolves through the blanket impl in `core`, with
  `Error = Infallible`. The per-enum `Invalid<Name>` error structs are gone, and
  a new `const fn raw()` returns the wire value. BITLOOKUP enums are unaffected:
  they name bit positions, not field values.
- **BREAKING** — `CodecError::DataTypeMismatch` no longer carries the offending
  value. Its `value: PgnValue` field is replaced by `value_kind: &'static str`,
  holding the variant name.

  The old field embedded a whole `PgnValue`, whose `Bytes` variant holds an
  inline payload buffer. That made `CodecError`, `SerializationError` and
  `DeserializationError` 264 bytes each, so every `Result` in the codec moved
  264 bytes through every `?`, on targets with as little as 20 KB of RAM. The
  value was never read: it only fed the `Display` output.

  The three types now measure 32, 40 and 40 bytes on a 64-bit host, and about
  half that on a 32-bit target. Error messages keep naming the type that was
  found, so the diagnostic value is unchanged.
- `FieldKind` now derives `Copy`. It is a field-less enum, and the missing
  derive was forcing a pointless clone on the deserialization error path.

### Licensing
- Now dual `MIT OR Apache-2.0`, at your option — the Rust ecosystem convention.
  MIT alone kept GPLv2 compatibility but offered no patent grant; Apache-2.0
  alone would have lost that compatibility. `LICENSE` becomes `LICENSE-MIT`,
  joined by `LICENSE-APACHE` and a `NOTICE`.
- The `NOTICE` settles a compliance gap: `canboat.json` is Apache-2.0 and ships
  inside the crate, but no copy of that licence did. It and the code generated
  from it — PGN names, descriptions, lookup variants — stay under Apache-2.0,
  © Kees Verruijt.

### Removed
- `embedded-can`, unused anywhere in the crate.
- `embassy-executor` from the dev-dependencies, unused.
- The `macros` feature of the optional `tokio` dependency; no macro of it is used
  outside the dev-dependency, which pulls `full` on its own.
- `.cargo-ignore` removed because unused.

### Fixed
- `STRING_LAU` fields are off by one no more. The declared length counts itself
  and the encoding byte, so the text is two bytes shorter — the reader took one
  byte too many and the writer emitted one more than it announced. Reader and
  writer being wrong in the same direction, round trips passed while every frame
  on the wire was malformed. 129285 never decoded a real message.
- A repeating group whose counter reads all ones is empty, not full. That value
  is the N2K "not available" sentinel: a GNSS receiver with no DGNSS station
  sends 0xFF, which was read as 255 reference stations. Every real 129029 on the
  bus was rejected. The count is now also clamped to what the frame carries, so a
  short group yields the repetitions present instead of discarding the message.
- A `STRING_FIX` reads what the frame holds rather than its declared capacity.
  Navico 130821 reserves 230 bytes for its text and sends about 155, the real
  length being carried by the Fast Packet header; the field is a maximum, not a
  fixed size. Same for Simnet 130856.
- A truncated CAN frame no longer aborts the decoder. `BitReader::seek` accepts
  any position, so the cursor could sit past the end of the buffer; computing the
  remaining room then underflowed. Any short frame addressed to a polymorphic PGN
  was enough to bring a node down. All cursor arithmetic is now saturating.
- Scaled values round instead of truncating on encode. Dividing by the resolution
  and casting shifted every field one LSB towards zero: 23.767 at 0.001 became
  23.766, and 29 of the 42 default PGNs failed to survive a decode/encode cycle.
- A `Duration` wider than 24 bits and carrying a resolution is held in an `f64`.
  That kind takes its own branch in the generator, which kept the old 32-bit
  threshold: 21 fields across 12 PGNs stayed `f32` while the engine had moved to
  `F64`, so their setter rejected every payload and the PGN decoded nothing.
- A field wider than 24 bits and carrying a resolution is held in an `f64`. `f32`
  represents every integer only up to 2^24, so a 32-bit latitude scaled by 1e-7
  drifted by up to 67 raw units — 0.75 m on the ground. 25 fields across 15 PGNs
  of the default manifest are affected, and those PGNs grow by 4 bytes per field:
  129025 goes from 8 to 16 bytes.
- A lookup field narrower than its enum's repr decodes. The repr follows the
  CANboat `MaxValue`, a declared range rather than a width: `ENTERTAINMENT_PLAY_STATUS`
  declares 65535 but rides in 8 bits, so the engine yielded `U8` against a setter
  expecting `U16`. The generated accessors now take the field's bit length and
  convert through the repr.
- `DYNAMIC_FIELD_KEY`, `DYNAMIC_FIELD_LENGTH` and `FIELD_INDEX` map to `Number`.
  They are fixed-width integers despite the naming — they carry a key, an index
  or a length — but fell through to `Unimplemented` and were rejected.
  `DYNAMIC_FIELD_VALUE` and `VARIABLE` stay unsupported: they have no `BitLength`.
- `FLOAT` fields decode. CANboat defines them as raw IEEE-754 singles, but the
  engine handled the kind in neither direction and rejected them with
  `UnsupportedFieldKind`, while the generator typed them as signed integers —
  their resolution of 1 put them on the scaled-integer path. 10 fields across
  129045, 130321 and four Garmin autopilot variants of 126720, all `full-pgns`.
- AIS Class A and B position reports (129038, 129039) decode. Both defects below
  hit them, and both PGNs ship in the default manifest, so no frame could be read.
- `BINARY` fields that do not fill whole bytes are read and written as scalars.
  The generator already typed them that way; the engine rejected them with
  `InvalidFieldBits`. 9 fields, including the 19-bit `CommunicationState` of
  129038, 129039, 129793 and 129798.
- A lookup value CANboat does not name no longer sinks the whole message. Every
  lookup enum gains an `Unrecognized(repr)` variant holding the raw value, and
  `From` replaces the fallible conversion. `TIME_STAMP` names only 60..=63 while
  0..=59 are ordinary seconds, so an AIS frame died on its timestamp; 85 lookup
  fields of the default manifest had enums narrower than their bit range.

  Cost: a lookup field now occupies twice its repr — tag plus payload. PGN 60928
  goes from 16 to 20 bytes, `ManufacturerCode` from 2 to 4. `generated_sizes_test`
  records the new figures.
- `BITLOOKUP` fields wider than 8 bits now deserialize. The generated
  `field_mut` demanded a `PgnValue::U8` for every bitmask regardless of width,
  while the engine and the struct field agree on U8/U16/U32/U64 by bit length.
  Any wider bitmask therefore failed with `FieldAssignmentFailed`, taking the
  whole message down with it.

  A bitmask is a plain unsigned integer, not an exclusive enum, so it no longer
  takes the `Lookup` path in the setter — the same generic path the getter
  already used. 7 fields across 3 PGNs were affected, including the two
  `Discrete Status` fields of 127489 (Engine Parameters Dynamic), which ships in
  the default manifest.
- Polymorphic PGNs are now selected by every field carrying a CANboat `Match`,
  not by field #1 alone. That first field is `Manufacturer Code` on every
  proprietary PGN, so all variants of one manufacturer collided: `from_payload`
  returned the first one and deserialized the payload with the wrong descriptor,
  silently and without an error. A Simnet 65305 "Pilot Mode" frame decoded as
  "Device Status".

  6 PGNs and 64 variants were affected — 126720, 130850, 65305, 130842, 130851
  and 130825, all of them `full-pgns` only. The default manifest never contained
  one. Variants are now emitted most-constrained-first, so a specific variant is
  tried before the generic one it would otherwise be swallowed by.
- Removed the crate-wide `allow(clippy::large_enum_variant, clippy::result_large_err)`.
  It was silencing the very lint that reported the oversized errors above.
  The three enums that legitimately carry an inline buffer — `PgnValue`,
  `SupervisorCommand` and `ProcessResult` — now carry a local `allow` explaining
  why: the lint suggests `Box`, which needs `alloc`, and this crate has none.

### Internal
- `cargo clippy` now fails the CI on any warning, and the toolchain is pinned to
  1.96.0. Clippy ran without teeth before: warnings printed, the job stayed
  green, and the lint that reported the oversized errors above went unheeded for
  releases.
- `build.rs` watches `build_core/`. Editing the generator otherwise left stale
  code in `OUT_DIR` and produced compiler errors matching no source.

## [0.4.0] - 2026-07-22
### Added
- `AddressClaimStrategy` enum with `Fixed`, `SelfConfigurable` and
  `Arbitrary` variants, letting a device declare how it may claim addresses.
- `ClaimError::InconsistentStrategy`, returned when the NAME's AAC bit
  contradicts the chosen strategy.
- Session timeout: an incomplete session whose slot goes 500 ms without a new
  fragment is released and its slot reused. Late fragments are ignored rather
  than appended to stale data.
- Four cumulative diagnostic counters on `FastPacketAssembler`, read through
  `expired_sessions()`, `pool_exhausted()`, `lost_fragments()` and
  `rejected_frames()`. The first three report dropped data and should stay at
  zero on a healthy bus:
  - `expired_sessions` — an incomplete session was reclaimed after timing out.
  - `pool_exhausted` — a new message was refused, every slot being in use.
  - `lost_fragments` — a continuation frame arrived out of sequence, or with no
    live session behind it.

  The fourth is not a loss and is expected to be non-zero on a real bus:
  - `rejected_frames` — a first frame announced a size outside the Fast Packet
    range, so the frame is not a message this assembler handles.

### Changed
- **BREAKING**: `claim_address` now takes an `AddressClaimStrategy` instead
  of a raw `preferred_address: u8`.
- AAC capability is no longer inferred from NAME bit 63 alone.
- **BREAKING** — a node may now claim any address in `0..=251`, up from
  `0..=207`, and an Arbitrary Address Capable node walks upwards from its
  preferred address over that whole range instead of jumping into `128..=207`.

  J1939-81 reserves `0..=127` for SAE-assigned preferred addresses and keeps
  `128..=247` for self-configurable nodes, but NMEA 2000 does not inherit that
  split. The reference C++ stack caps addresses at `251`, its documentation
  states that "each device will get device source address (0-251)", and a
  28-minute capture of an 18-device bus shows every node — all Arbitrary
  Address Capable — between 0 and 43. The previous range parked a node in an
  empty part of the bus, where arbitration never happens.

  `MARINE_DYNAMIC_START`, `MARINE_DYNAMIC_END` and `MARINE_DYNAMIC_COUNT` are
  replaced by `MIN_CLAIMABLE`, `MAX_CLAIMABLE` and `CLAIMABLE_COUNT`.
- **BREAKING** — `FastPacketAssembler::process_frame` now takes `now_ms: u32`
  and `pgn: u32` in addition to the source address and payload. Sessions are
  keyed by (source, PGN, sequence id), so a device interleaving two Fast Packet
  PGNs no longer corrupts either message.

### Internal
- `cargo clippy` is clean again. The `allow` covering the code generated by
  `build.rs` was an outer attribute, so it only applied to the single `use`
  that followed it and left every generated item linted; it now sits on the
  including modules. Also removes a no-op `& 0xFF` on a `u8` in `IsoName` and
  two `drop()` calls on futures that do not implement `Drop`. No behaviour or
  API change.

## [0.3.2] - 2026-07-11
### Added
- **`full-pgns` feature**: generate code for every PGN the library currently supports, without hand-writing a manifest. Ideal for bridges/gateways that must handle anything on the bus. Backed by the bundled `build_core/var/pgn_manifest.full.json`. Selection precedence is `KORRI_N2K_MANIFEST_PATH` > `full-pgns` > default manifest.

### Changed
- Refactored `README.md` to introduce the "full-pgns" feature.

### Docs
- **docs**: remove outdated and inaccurate canboat.json analysis

## [0.3.1] - 2026-07-03
### Fixed
- **codec engine**: `FieldKind::IsoName` (the 64-bit device-identity field, e.g. `DataSourceNetworkIdName` in PGN 126985 "Alert Text") had no match arm in `write_field`/`read_field_value`, falling through to `UnsupportedFieldKind`. Any PGN carrying an `IsoName` field failed `to_payload()`/`from_payload()` unconditionally. Now handled like `Number`/`Pgn` (plain unsigned integer, no sign/resolution).

### Changed
- **README**: clarified upfront that the library is bidirectional (send *and* receive). Split the "receive" example per runtime — `AddressFrames::recv()` returns `Option<CanFrame>` under `tokio` but `CanFrame` directly under `embassy` (the channel never closes), so the previous shared snippet didn't compile under the default `embassy` feature.

## [0.3.0] - 2026-06-20
### Added
- **`tokio` runtime feature**: `AddressService` / `AddressRunner` / `AddressHandle` / `AddressFrames` built on `tokio::sync::mpsc`, for `std` targets such as Linux/SocketCAN.
- **`std` feature**: enables building on hosted targets (`#![no_std]` is now conditional on `not(feature = "std")`).
- **`TokioTimer`**: a ready-to-use `KorriTimer` implementation backed by `tokio::time`, re-exported at the crate root (`korri_n2k::TokioTimer`).
- Integration tests covering the Tokio supervisor (PGN queueing, CAN-bus error, command/frame channel close).

### Changed
- **BREAKING**: `embassy` is now an explicit feature, enabled by default (`default = ["embassy"]`). `embassy-time` and `embassy-sync` became optional dependencies. Users who build with `default-features = false` must now opt into `embassy` (or `tokio`) explicitly.
- `embassy` and `tokio` are mutually exclusive; enabling both triggers a `compile_error!`.
- Refactored `README.md`: runtimes table, honest allocation notes for the `tokio` mode, PGN-manifest selection highlighted, and a roadmap section.

## [0.2.1] - 2026-06-12
### Fixed
- **address_claiming**: A non-AAC node that loses arbitration now returns `Err(ClaimError::NoAddressAvailable)` instead of `Ok(254)`. Previously, the J1939 null address (0xFE) was silently treated as a valid claimed address, causing the node to keep sending frames with an illegal source address.
- **address_manager**: `reclaim()` no longer sets `current_address` to 255 before the async call. If reclaim fails with a bus error, the error is now returned to the caller. If no address is available, the node is marked with the null address (0xFE) instead of quietly continuing with the global broadcast address (0xFF) as its source.

## [0.2.0] - 2026-04-02
### Added
- GitHub Actions CI/CD pipeline for automated testing on Linux, ARM Cortex-M targets, Risc-V targets (Xtensa WIP).

### Changed
- **BREAKING**: Migrated from `async-trait` to native Rust **Async Functions in Traits (AFIT)**. The library is now 100% allocation-free (yay!).
- Refactored `README.md` to highlight the "Socket" architecture and provide a clearer implementation guide.
- Streamlined `Cargo.toml` and project structure.
- Moved `annexes/` to `docs/` for better standard compliance.

### Removed
- **BREAKING**: Moved hardware-specific examples to a dedicated external repository.
- Obsolete bash scripts and redundant build-time tools.

## [0.1.1] - 2025-10-29
### Added
- `AddressService` supervisor wrapping `AddressManager` with optional command/frame channels.
- Integration test `supervisor_queues_and_sends_pgn` to validate the supervisor flow.
- Lightweight README highlighting key features and pointing to BSP examples.

### Changed
- `AddressManager` now exposes `send_payload` for pre-serialized frames (used by the supervisor).

## [0.1.0] - 2025-10-24
### Added
- Initial public release (PGN generation, Fast Packet, AddressManager)

## [TEMPLATE]
### Added
### Changed
### Removed
### Fixed
### Security
