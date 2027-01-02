//! `new()` on a variant has to encode as that variant: its CANboat `Match` fields are set.
use korri_n2k::infra::codec::traits::PgnData;
use korri_n2k::protocol::messages::*;

fn encode(pgn: &impl PgnData) -> Vec<u8> {
    let mut buffer = [0u8; 256];
    let len = pgn.to_payload(&mut buffer).expect("encode");
    buffer[..len].to_vec()
}

#[test]
fn iso_transport_variants_start_with_their_group_function() {
    let cases = [
        (
            encode(
                &Pgn60416::IsoTransportProtocolConnectionManagementRequestToSend(
                    Pgn60416IsoTransportProtocolConnectionManagementRequestToSend::new(),
                ),
            ),
            [0x10, 0, 0, 0, 0, 0, 0, 0],
        ),
        (
            encode(
                &Pgn60416::IsoTransportProtocolConnectionManagementClearToSend(
                    Pgn60416IsoTransportProtocolConnectionManagementClearToSend::new(),
                ),
            ),
            [0x11, 0, 0, 0xFF, 0xFF, 0, 0, 0],
        ),
        (
            encode(
                &Pgn60416::IsoTransportProtocolConnectionManagementEndOfMessage(
                    Pgn60416IsoTransportProtocolConnectionManagementEndOfMessage::new(),
                ),
            ),
            [0x13, 0, 0, 0, 0xFF, 0, 0, 0],
        ),
        (
            encode(
                &Pgn60416::IsoTransportProtocolConnectionManagementBroadcastAnnounce(
                    Pgn60416IsoTransportProtocolConnectionManagementBroadcastAnnounce::new(),
                ),
            ),
            [0x20, 0, 0, 0, 0xFF, 0, 0, 0],
        ),
        (
            encode(&Pgn60416::IsoTransportProtocolConnectionManagementAbort(
                Pgn60416IsoTransportProtocolConnectionManagementAbort::new(),
            )),
            [0xFF, 0, 0xFF, 0xFF, 0xFF, 0, 0, 0],
        ),
    ];
    for (written, expected) in cases {
        assert_eq!(written, expected);
    }
}

/// Manufacturer 1855 on 11 bits, 2 reserved bits set, industry 4 on 3 bits.
#[test]
fn proprietary_variant_carries_its_manufacturer() {
    let written = encode(&Pgn130821::FurunoUnknown130821(
        Pgn130821FurunoUnknown130821::new(),
    ));
    assert_eq!(written, [0x3F, 0x9F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

/// Garmin: two of the six `Match` fields are plain numbers.
#[cfg(feature = "full-pgns")]
#[test]
fn number_discriminators_are_set() {
    let written = encode(&Pgn126720::GarminAhrsAttDeviceFlags(
        Pgn126720GarminAhrsAttDeviceFlags::new(),
    ));
    assert_eq!(
        written,
        [0xE5, 0x98, 0x6C, 0x07, 0x02, 0x02, 0x41, 0x00, 0, 0, 0, 0]
    );
}

#[cfg(feature = "full-pgns")]
macro_rules! variants {
    ($($pgn:ident::$variant:ident($body:ident)),+ $(,)?) => {
        /// (PGN, variant, whether `new()` decodes back as that variant).
        fn round_trips() -> Vec<(&'static str, &'static str, bool)> {
            vec![$((
                stringify!($pgn),
                stringify!($variant),
                matches!(
                    $pgn::from_payload(&encode(&$pgn::$variant($body::new()))),
                    Ok($pgn::$variant(_))
                ),
            )),+]
        }
    };
}

#[cfg(feature = "full-pgns")]
#[test]
fn every_variant_decodes_back_as_itself() {
    let lost: Vec<_> = round_trips()
        .into_iter()
        .filter(|(_, _, same)| !same)
        .map(|(_, variant, _)| variant)
        .collect();
    // CANboat gives `SimnetEvent` the constraints of `SimnetAlarm` minus event type 255,
    // where it has a reserved byte: reserved bits go out as ones, so the two are the same.
    assert_eq!(lost, ["SimnetEvent"]);
}

/// A variant added by a CANboat update must be added to the list below.
#[cfg(feature = "full-pgns")]
#[test]
fn every_variant_of_the_database_is_listed() {
    use std::collections::BTreeSet;
    let parse = |json: &str| serde_json::from_str::<serde_json::Value>(json).unwrap();
    let database = parse(include_str!("../build_core/var/canboat.json"));
    let manifest = parse(include_str!("../build_core/var/pgn_manifest.full.json"));
    let compiled: BTreeSet<u64> = manifest["pgns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_u64().unwrap())
        .collect();
    let expected: BTreeSet<String> = database["PGNs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pgn| compiled.contains(&pgn["PGN"].as_u64().unwrap()) && pgn["Fallback"] != true)
        .filter(|pgn| {
            let mut fields = pgn["Fields"].as_array().into_iter().flatten();
            fields.any(|field| !field["Match"].is_null())
        })
        .map(|pgn| format!("pgn{}{}", pgn["PGN"], pgn["Id"].as_str().unwrap()).to_lowercase())
        .collect();
    let listed: BTreeSet<String> = round_trips()
        .iter()
        .map(|(pgn, variant, _)| format!("{pgn}{variant}").to_lowercase())
        .collect();
    assert_eq!(listed, expected);
}

#[cfg(feature = "full-pgns")]
variants! {
    Pgn60416::IsoTransportProtocolConnectionManagementRequestToSend(Pgn60416IsoTransportProtocolConnectionManagementRequestToSend),
    Pgn60416::IsoTransportProtocolConnectionManagementClearToSend(Pgn60416IsoTransportProtocolConnectionManagementClearToSend),
    Pgn60416::IsoTransportProtocolConnectionManagementEndOfMessage(Pgn60416IsoTransportProtocolConnectionManagementEndOfMessage),
    Pgn60416::IsoTransportProtocolConnectionManagementBroadcastAnnounce(Pgn60416IsoTransportProtocolConnectionManagementBroadcastAnnounce),
    Pgn60416::IsoTransportProtocolConnectionManagementAbort(Pgn60416IsoTransportProtocolConnectionManagementAbort),
    Pgn65280::FurunoHeave(Pgn65280FurunoHeave),
    Pgn65280::HondaEngineData(Pgn65280HondaEngineData),
    Pgn65280::YanmarEngineDataA(Pgn65280YanmarEngineDataA),
    Pgn65280::MaretronKeelPosition(Pgn65280MaretronKeelPosition),
    Pgn65280::MercuryEngineData(Pgn65280MercuryEngineData),
    Pgn65280::NavicoDeviceStatus(Pgn65280NavicoDeviceStatus),
    Pgn65280::BepMarineCzoneCircuitControl(Pgn65280BepMarineCzoneCircuitControl),
    Pgn65280::SleipnerThrusterCommand(Pgn65280SleipnerThrusterCommand),
    Pgn65281::YanmarEngineDataB(Pgn65281YanmarEngineDataB),
    Pgn65281::BepMarineProprietaryPgn65281(Pgn65281BepMarineProprietaryPgn65281),
    Pgn65282::MaretronNumberOfChannels(Pgn65282MaretronNumberOfChannels),
    Pgn65282::BepMarineCzoneAlarmEvent(Pgn65282BepMarineCzoneAlarmEvent),
    Pgn65283::BepMarineCzoneChannelState(Pgn65283BepMarineCzoneChannelState),
    Pgn65284::MaretronProprietaryDcBreakerCurrent(Pgn65284MaretronProprietaryDcBreakerCurrent),
    Pgn65284::HondaEngineAlerts(Pgn65284HondaEngineAlerts),
    Pgn65284::BepMarineCzoneCircuitStatus(Pgn65284BepMarineCzoneCircuitStatus),
    Pgn65284::YanmarThrottleControl(Pgn65284YanmarThrottleControl),
    Pgn65285::AirmarBootStateAcknowledgment(Pgn65285AirmarBootStateAcknowledgment),
    Pgn65285::LowranceTemperature(Pgn65285LowranceTemperature),
    Pgn65285::MaretronUniversalConfigurationSf(Pgn65285MaretronUniversalConfigurationSf),
    Pgn65286::ChetcoDimmer(Pgn65286ChetcoDimmer),
    Pgn65286::AirmarBootStateRequest(Pgn65286AirmarBootStateRequest),
    Pgn65286::MaretronFluidFlowRate(Pgn65286MaretronFluidFlowRate),
    Pgn65287::AirmarAccessLevel(Pgn65287AirmarAccessLevel),
    Pgn65287::SimnetConfigureTemperatureSensor(Pgn65287SimnetConfigureTemperatureSensor),
    Pgn65287::MaretronTripVolume(Pgn65287MaretronTripVolume),
    Pgn65287::FurunoRemoteAnnounce(Pgn65287FurunoRemoteAnnounce),
    Pgn65290::SimnetPaddleWheelSpeedConfiguration(Pgn65290SimnetPaddleWheelSpeedConfiguration),
    Pgn65290::MaretronRotationalRate(Pgn65290MaretronRotationalRate),
    Pgn65290::BepMarineCzoneModuleAnnounce(Pgn65290BepMarineCzoneModuleAnnounce),
    Pgn65291::MaretronResistance(Pgn65291MaretronResistance),
    Pgn65292::SimnetClearFluidLevelWarnings(Pgn65292SimnetClearFluidLevelWarnings),
    Pgn65292::MaretronAutomationFunctionMaster(Pgn65292MaretronAutomationFunctionMaster),
    Pgn65293::SimnetLgc2000Configuration(Pgn65293SimnetLgc2000Configuration),
    Pgn65293::LowranceGpsConfiguration(Pgn65293LowranceGpsConfiguration),
    Pgn65293::DiverseYachtServicesLoadCell(Pgn65293DiverseYachtServicesLoadCell),
    Pgn65294::BepMarineProprietaryPgn65294(Pgn65294BepMarineProprietaryPgn65294),
    Pgn65295::BepMarineCzoneAlarm(Pgn65295BepMarineCzoneAlarm),
    Pgn65296::BepMarineProprietaryPgn65296(Pgn65296BepMarineProprietaryPgn65296),
    Pgn65297::BepMarineProprietaryPgn65297(Pgn65297BepMarineProprietaryPgn65297),
    Pgn65298::SuzukiEngineDataA(Pgn65298SuzukiEngineDataA),
    Pgn65299::SuzukiEngineDataB(Pgn65299SuzukiEngineDataB),
    Pgn65299::BepMarineCzoneAlarmStringRequest(Pgn65299BepMarineCzoneAlarmStringRequest),
    Pgn65300::SuzukiEngineDataC(Pgn65300SuzukiEngineDataC),
    Pgn65300::BepMarineProprietaryPgn65300(Pgn65300BepMarineProprietaryPgn65300),
    Pgn65300::CarlingSwitchboardStatus(Pgn65300CarlingSwitchboardStatus),
    Pgn65301::BepMarineCzone65301(Pgn65301BepMarineCzone65301),
    Pgn65302::SimnetApUnknown1(Pgn65302SimnetApUnknown1),
    Pgn65303::SuzukiEngineDataD(Pgn65303SuzukiEngineDataD),
    Pgn65303::LowranceVesselSetupEngineAndTankConfiguration(Pgn65303LowranceVesselSetupEngineAndTankConfiguration),
    Pgn65304::SuzukiEngineDataE(Pgn65304SuzukiEngineDataE),
    Pgn65304::BepMarineProprietaryPgn65304(Pgn65304BepMarineProprietaryPgn65304),
    Pgn65304::LowranceVesselSetupEngineAndTankConfigurationBroadcast(Pgn65304LowranceVesselSetupEngineAndTankConfigurationBroadcast),
    Pgn65304::SleipnerDeviceStatus(Pgn65304SleipnerDeviceStatus),
    Pgn65305::SimnetDeviceStatus(Pgn65305SimnetDeviceStatus),
    Pgn65305::SimnetDeviceStatusRequest(Pgn65305SimnetDeviceStatusRequest),
    Pgn65305::SimnetPilotMode(Pgn65305SimnetPilotMode),
    Pgn65305::SimnetDeviceModeRequest(Pgn65305SimnetDeviceModeRequest),
    Pgn65305::SimnetSailingProcessorStatus(Pgn65305SimnetSailingProcessorStatus),
    Pgn65306::BepMarineProprietaryPgn65306(Pgn65306BepMarineProprietaryPgn65306),
    Pgn65308::BepMarineProprietaryPgn65308(Pgn65308BepMarineProprietaryPgn65308),
    Pgn65309::NavicoWirelessBatteryStatus(Pgn65309NavicoWirelessBatteryStatus),
    Pgn65310::BepMarineProprietaryPgn65310(Pgn65310BepMarineProprietaryPgn65310),
    Pgn65311::BepMarineProprietaryPgn65311(Pgn65311BepMarineProprietaryPgn65311),
    Pgn65312::NavicoWirelessSignalStatus(Pgn65312NavicoWirelessSignalStatus),
    Pgn65313::NavicoDepthQuality(Pgn65313NavicoDepthQuality),
    Pgn65314::BepMarineProprietaryPgn65314(Pgn65314BepMarineProprietaryPgn65314),
    Pgn65314::YamahaGearStatus(Pgn65314YamahaGearStatus),
    Pgn65315::SuzukiTrollModeControl(Pgn65315SuzukiTrollModeControl),
    Pgn65316::BepMarineProprietaryPgn65316(Pgn65316BepMarineProprietaryPgn65316),
    Pgn65317::NavicoProprietary2(Pgn65317NavicoProprietary2),
    Pgn65323::SimnetDataSourceSelectionRequest(Pgn65323SimnetDataSourceSelectionRequest),
    Pgn65324::SimnetAnalogTelemetry(Pgn65324SimnetAnalogTelemetry),
    Pgn65325::BepMarineProprietaryPgn65325(Pgn65325BepMarineProprietaryPgn65325),
    Pgn65329::YamahaEngineDataA(Pgn65329YamahaEngineDataA),
    Pgn65330::BGProprietary(Pgn65330BGProprietary),
    Pgn65332::SimnetZcKey(Pgn65332SimnetZcKey),
    Pgn65332::SimnetZcKnob(Pgn65332SimnetZcKnob),
    Pgn65332::YanmarEngineDataC(Pgn65332YanmarEngineDataC),
    Pgn65340::SimnetAutopilotModeState(Pgn65340SimnetAutopilotModeState),
    Pgn65341::SimnetAutopilotAngle(Pgn65341SimnetAutopilotAngle),
    Pgn65344::YamahaEngineDataB(Pgn65344YamahaEngineDataB),
    Pgn65345::SeatalkPilotWindDatum(Pgn65345SeatalkPilotWindDatum),
    Pgn65346::YanmarEngineDataD(Pgn65346YanmarEngineDataD),
    Pgn65348::YanmarEngineDataE(Pgn65348YanmarEngineDataE),
    Pgn65349::YanmarEngineDataF(Pgn65349YanmarEngineDataF),
    Pgn65359::SeatalkPilotHeading(Pgn65359SeatalkPilotHeading),
    Pgn65360::SeatalkPilotLockedHeading(Pgn65360SeatalkPilotLockedHeading),
    Pgn65361::SeatalkSilenceAlarm(Pgn65361SeatalkSilenceAlarm),
    Pgn65371::SeatalkKeypadMessage(Pgn65371SeatalkKeypadMessage),
    Pgn65374::SeatalkKeypadHeartbeat(Pgn65374SeatalkKeypadHeartbeat),
    Pgn65379::SeatalkPilotMode(Pgn65379SeatalkPilotMode),
    Pgn65403::LumishoreLightStatus(Pgn65403LumishoreLightStatus),
    Pgn65408::AirmarDepthQualityFactor(Pgn65408AirmarDepthQualityFactor),
    Pgn65409::AirmarSpeedPulseCount(Pgn65409AirmarSpeedPulseCount),
    Pgn65410::AirmarDeviceInformation(Pgn65410AirmarDeviceInformation),
    Pgn65420::SimnetApUnknown3(Pgn65420SimnetApUnknown3),
    Pgn65424::YamahaEngineDataC(Pgn65424YamahaEngineDataC),
    Pgn65440::NavicoNaviopSwitchStatus(Pgn65440NavicoNaviopSwitchStatus),
    Pgn65441::NavicoNaviopSwitchControl(Pgn65441NavicoNaviopSwitchControl),
    Pgn65472::YamahaEngineDataD(Pgn65472YamahaEngineDataD),
    Pgn65480::SimnetAutopilotMode(Pgn65480SimnetAutopilotMode),
    Pgn126720::GarminAutopilotHeadingToSteer(Pgn126720GarminAutopilotHeadingToSteer),
    Pgn126720::GarminAutopilotRateOfTurn(Pgn126720GarminAutopilotRateOfTurn),
    Pgn126720::GarminAutopilotRateOfTurnOrder(Pgn126720GarminAutopilotRateOfTurnOrder),
    Pgn126720::GarminAutopilotSpeed(Pgn126720GarminAutopilotSpeed),
    Pgn126720::GarminAutopilotSystemVoltage(Pgn126720GarminAutopilotSystemVoltage),
    Pgn126720::GarminAutopilotTurnAngleOrder(Pgn126720GarminAutopilotTurnAngleOrder),
    Pgn126720::GarminAutopilotTurnAngleMeasured(Pgn126720GarminAutopilotTurnAngleMeasured),
    Pgn126720::GarminAutopilotEngineRpmA(Pgn126720GarminAutopilotEngineRpmA),
    Pgn126720::GarminAutopilotEngineRpmB(Pgn126720GarminAutopilotEngineRpmB),
    Pgn126720::GarminAutopilotResponseSetting(Pgn126720GarminAutopilotResponseSetting),
    Pgn126720::GarminAutopilotModeState(Pgn126720GarminAutopilotModeState),
    Pgn126720::GarminAutopilotHeartbeat(Pgn126720GarminAutopilotHeartbeat),
    Pgn126720::GarminDayMode(Pgn126720GarminDayMode),
    Pgn126720::GarminNightMode(Pgn126720GarminNightMode),
    Pgn126720::GarminColorMode(Pgn126720GarminColorMode),
    Pgn126720::GarminAhrsAttCogSourceValidFlag(Pgn126720GarminAhrsAttCogSourceValidFlag),
    Pgn126720::GarminAhrsAttDeviceFlags(Pgn126720GarminAhrsAttDeviceFlags),
    Pgn126720::GarminAhrsAttNonDefaultCalibrationMatrixPresent(Pgn126720GarminAhrsAttNonDefaultCalibrationMatrixPresent),
    Pgn126720::GarminAhrsAttSetNorthState(Pgn126720GarminAhrsAttSetNorthState),
    Pgn126720::GarminAutopilotManeuver(Pgn126720GarminAutopilotManeuver),
    Pgn126720::Seatalk1PilotMode(Pgn126720Seatalk1PilotMode),
    Pgn126720::Seatalk1DeviceIdentification(Pgn126720Seatalk1DeviceIdentification),
    Pgn126720::Seatalk1DisplayBrightness(Pgn126720Seatalk1DisplayBrightness),
    Pgn126720::Seatalk1DisplayColor(Pgn126720Seatalk1DisplayColor),
    Pgn126720::Seatalk1Keystroke(Pgn126720Seatalk1Keystroke),
    Pgn126720::Seatalk1PilotHullType(Pgn126720Seatalk1PilotHullType),
    Pgn126720::SeatalkPilotAutoTurn(Pgn126720SeatalkPilotAutoTurn),
    Pgn126720::AirmarSpeedFilterNone(Pgn126720AirmarSpeedFilterNone),
    Pgn126720::AirmarSpeedFilterIir(Pgn126720AirmarSpeedFilterIir),
    Pgn126720::AirmarTemperatureFilterNone(Pgn126720AirmarTemperatureFilterNone),
    Pgn126720::AirmarTemperatureFilterIir(Pgn126720AirmarTemperatureFilterIir),
    Pgn126720::MaretronDeviationCalibrationResponse(Pgn126720MaretronDeviationCalibrationResponse),
    Pgn126720::FusionMediaControl(Pgn126720FusionMediaControl),
    Pgn126720::FusionSiriusControl(Pgn126720FusionSiriusControl),
    Pgn126720::FusionRequestStatus(Pgn126720FusionRequestStatus),
    Pgn126720::FusionSetSource(Pgn126720FusionSetSource),
    Pgn126720::FusionSetMute(Pgn126720FusionSetMute),
    Pgn126720::FusionSetZoneVolume(Pgn126720FusionSetZoneVolume),
    Pgn126720::FusionSetAllVolumes(Pgn126720FusionSetAllVolumes),
    Pgn126720::FusionSetPower(Pgn126720FusionSetPower),
    Pgn126720::AirmarAttitudeOffset(Pgn126720AirmarAttitudeOffset),
    Pgn126720::AirmarCalibrateCompass(Pgn126720AirmarCalibrateCompass),
    Pgn126720::AirmarTrueWindOptions(Pgn126720AirmarTrueWindOptions),
    Pgn126720::AirmarSimulateMode(Pgn126720AirmarSimulateMode),
    Pgn126720::AirmarCalibrateDepth(Pgn126720AirmarCalibrateDepth),
    Pgn126720::AirmarCalibrateSpeed(Pgn126720AirmarCalibrateSpeed),
    Pgn126720::AirmarCalibrateTemperature(Pgn126720AirmarCalibrateTemperature),
    Pgn126720::AirmarMasterReset(Pgn126720AirmarMasterReset),
    Pgn126720::AirmarNmea2000Options(Pgn126720AirmarNmea2000Options),
    Pgn126720::AirmarResetEeprom(Pgn126720AirmarResetEeprom),
    Pgn126720::FusionMenuActionCommand(Pgn126720FusionMenuActionCommand),
    Pgn126720::FusionRequestMenuCount(Pgn126720FusionRequestMenuCount),
    Pgn126720::FusionRequestMenuItems(Pgn126720FusionRequestMenuItems),
    Pgn126720::FusionRequestMenuLockId(Pgn126720FusionRequestMenuLockId),
    Pgn126720::FusionSetSetting(Pgn126720FusionSetSetting),
    Pgn126720::FusionTunerCommand(Pgn126720FusionTunerCommand),
    Pgn126720::FusionSetAuxGain(Pgn126720FusionSetAuxGain),
    Pgn126720::FusionSetBalance(Pgn126720FusionSetBalance),
    Pgn126720::FusionSetLowPassFilter(Pgn126720FusionSetLowPassFilter),
    Pgn126720::FusionSetSublevel(Pgn126720FusionSetSublevel),
    Pgn126720::FusionSetVolumeLimit(Pgn126720FusionSetVolumeLimit),
    Pgn126720::FusionSetZoneName(Pgn126720FusionSetZoneName),
    Pgn126720::FusionSetEqualizer(Pgn126720FusionSetEqualizer),
    Pgn126720::FusionSetAllSublevels(Pgn126720FusionSetAllSublevels),
    Pgn126720::FusionSetDeviceName(Pgn126720FusionSetDeviceName),
    Pgn126720::AirmarAddressableMultiFrame(Pgn126720AirmarAddressableMultiFrame),
    Pgn126720::MaretronProprietaryConfiguration(Pgn126720MaretronProprietaryConfiguration),
    Pgn126720::CarlingDcConfigurationCommand(Pgn126720CarlingDcConfigurationCommand),
    Pgn126720::LumishoreProprietary(Pgn126720LumishoreProprietary),
    Pgn130817::SleipnerThrusterStatusPpc820(Pgn130817SleipnerThrusterStatusPpc820),
    Pgn130817::SleipnerThrusterStatusPpc520(Pgn130817SleipnerThrusterStatusPpc520),
    Pgn130817::NavicoFeatureUnlock(Pgn130817NavicoFeatureUnlock),
    Pgn130817::LowranceProductInformation(Pgn130817LowranceProductInformation),
    Pgn130817::FurunoSvControl(Pgn130817FurunoSvControl),
    Pgn130817::MaretronAnnunciatorCapabilities(Pgn130817MaretronAnnunciatorCapabilities),
    Pgn130817::BepMarineCzoneStatusExtended(Pgn130817BepMarineCzoneStatusExtended),
    Pgn130819::SimnetRequestReprogram(Pgn130819SimnetRequestReprogram),
    Pgn130819::MaretronAlertTransmission(Pgn130819MaretronAlertTransmission),
    Pgn130819::WebastoHvacCommand(Pgn130819WebastoHvacCommand),
    Pgn130819::FurunoDeadReckoningConfiguration(Pgn130819FurunoDeadReckoningConfiguration),
    Pgn130819::BepMarineCzone130819(Pgn130819BepMarineCzone130819),
    Pgn130821::NavicoAsciiData(Pgn130821NavicoAsciiData),
    Pgn130821::FurunoUnknown130821(Pgn130821FurunoUnknown130821),
    Pgn130821::MaretronAlertText(Pgn130821MaretronAlertText),
    Pgn130821::BepMarineProprietaryPgn130821(Pgn130821BepMarineProprietaryPgn130821),
    Pgn130825::MercuryCruiseControlData(Pgn130825MercuryCruiseControlData),
    Pgn130825::MaretronDataInstanceChannelCorrelation(Pgn130825MaretronDataInstanceChannelCorrelation),
    Pgn130825::NavicoAlarm(Pgn130825NavicoAlarm),
    Pgn130825::BepMarineProprietaryPgn130825(Pgn130825BepMarineProprietaryPgn130825),
    Pgn130825::MercuryCommandResponse(Pgn130825MercuryCommandResponse),
    Pgn130826::MaretronSwitchIndicatorStatus(Pgn130826MaretronSwitchIndicatorStatus),
    Pgn130826::BepMarineProprietaryPgn130826(Pgn130826BepMarineProprietaryPgn130826),
    Pgn130826::MercuryBamDigitalDataProxy(Pgn130826MercuryBamDigitalDataProxy),
    Pgn130827::FurunoNavpilotStatus(Pgn130827FurunoNavpilotStatus),
    Pgn130827::LowranceUnknown(Pgn130827LowranceUnknown),
    Pgn130827::SleipnerThrusterStatus(Pgn130827SleipnerThrusterStatus),
    Pgn130828::SimnetSetSerialNumber(Pgn130828SimnetSetSerialNumber),
    Pgn130828::MaretronDometicHvacControlStatus(Pgn130828MaretronDometicHvacControlStatus),
    Pgn130828::SleipnerDeviceStatusFast(Pgn130828SleipnerDeviceStatusFast),
    Pgn130829::MercuryEngineStatus(Pgn130829MercuryEngineStatus),
    Pgn130830::MaretronDometicHvacStatus(Pgn130830MaretronDometicHvacStatus),
    Pgn130830::SuzukiEngineData(Pgn130830SuzukiEngineData),
    Pgn130831::MaretronUniversalConfigurationFp(Pgn130831MaretronUniversalConfigurationFp),
    Pgn130831::SuzukiEngineAndStorageDeviceConfig(Pgn130831SuzukiEngineAndStorageDeviceConfig),
    Pgn130832::MaretronVesselOperatingMode(Pgn130832MaretronVesselOperatingMode),
    Pgn130832::SimnetFuelUsedHighResolution(Pgn130832SimnetFuelUsedHighResolution),
    Pgn130833::MaretronVesselDataRecorderStatus(Pgn130833MaretronVesselDataRecorderStatus),
    Pgn130833::BGUserAndRemoteRename(Pgn130833BGUserAndRemoteRename),
    Pgn130833::FurunoShipParametersAndAntennaPosition(Pgn130833FurunoShipParametersAndAntennaPosition),
    Pgn130834::MaretronSmsStatus(Pgn130834MaretronSmsStatus),
    Pgn130834::SimnetEngineAndTankConfiguration(Pgn130834SimnetEngineAndTankConfiguration),
    Pgn130834::FurunoSpeedCalculationPosition(Pgn130834FurunoSpeedCalculationPosition),
    Pgn130835::MaretronSmsTextMessage(Pgn130835MaretronSmsTextMessage),
    Pgn130835::SimnetSetEngineAndTankConfiguration(Pgn130835SimnetSetEngineAndTankConfiguration),
    Pgn130836::SimnetFluidLevelSensorConfiguration(Pgn130836SimnetFluidLevelSensorConfiguration),
    Pgn130836::MaretronSwitchStatusCounter(Pgn130836MaretronSwitchStatusCounter),
    Pgn130837::SuzukiEngineSensorData(Pgn130837SuzukiEngineSensorData),
    Pgn130837::SimnetFuelFlowTurbineConfiguration(Pgn130837SimnetFuelFlowTurbineConfiguration),
    Pgn130837::MaretronSwitchStatusTimer(Pgn130837MaretronSwitchStatusTimer),
    Pgn130838::MaretronBnwas(Pgn130838MaretronBnwas),
    Pgn130838::SuzukiFuelManagement(Pgn130838SuzukiFuelManagement),
    Pgn130838::SimnetFluidLevelWarning(Pgn130838SimnetFluidLevelWarning),
    Pgn130839::SimnetPressureSensorConfiguration(Pgn130839SimnetPressureSensorConfiguration),
    Pgn130840::MaretronGenericSensor(Pgn130840MaretronGenericSensor),
    Pgn130840::SimnetDataSourceSelection(Pgn130840SimnetDataSourceSelection),
    Pgn130841::MaretronCanFrameForwarding(Pgn130841MaretronCanFrameForwarding),
    Pgn130842::SimnetAisClassBStaticDataMsg24PartA(Pgn130842SimnetAisClassBStaticDataMsg24PartA),
    Pgn130842::SimnetAisClassBStaticDataMsg24PartB(Pgn130842SimnetAisClassBStaticDataMsg24PartB),
    Pgn130842::SimnetAisSilentMode(Pgn130842SimnetAisSilentMode),
    Pgn130842::MaretronWindlassOperatingStatus(Pgn130842MaretronWindlassOperatingStatus),
    Pgn130842::FurunoSixDegreesOfFreedomMovement(Pgn130842FurunoSixDegreesOfFreedomMovement),
    Pgn130843::MaretronWindlassControlCommand(Pgn130843MaretronWindlassControlCommand),
    Pgn130843::FurunoHeelAngleRollInformation(Pgn130843FurunoHeelAngleRollInformation),
    Pgn130843::SimnetSonarStatusFrequencyAndDspVoltage(Pgn130843SimnetSonarStatusFrequencyAndDspVoltage),
    Pgn130844::CarlingProprietary(Pgn130844CarlingProprietary),
    Pgn130847::NavicoAsciiIdentifier(Pgn130847NavicoAsciiIdentifier),
    Pgn130847::SeatalkNodeStatistics(Pgn130847SeatalkNodeStatistics),
    Pgn130848::SeatalkWaypointInformation(Pgn130848SeatalkWaypointInformation),
    Pgn130849::NavicoProprietaryFp(Pgn130849NavicoProprietaryFp),
    Pgn130849::FurunoRemoteHost(Pgn130849FurunoRemoteHost),
    Pgn130850::SimnetCommandApStandby(Pgn130850SimnetCommandApStandby),
    Pgn130850::SimnetCommandApNodrift(Pgn130850SimnetCommandApNodrift),
    Pgn130850::SimnetCommandApWind(Pgn130850SimnetCommandApWind),
    Pgn130850::SimnetCommandApNav(Pgn130850SimnetCommandApNav),
    Pgn130850::SimnetCommandApHeading(Pgn130850SimnetCommandApHeading),
    Pgn130850::SimnetCommandApTack(Pgn130850SimnetCommandApTack),
    Pgn130850::SimnetCommandApFollowUp(Pgn130850SimnetCommandApFollowUp),
    Pgn130850::SimnetCommandApChangeCourse(Pgn130850SimnetCommandApChangeCourse),
    Pgn130850::SimnetEventCommandTimer(Pgn130850SimnetEventCommandTimer),
    Pgn130850::SimnetAlarm(Pgn130850SimnetAlarm),
    Pgn130850::SimnetApCommand(Pgn130850SimnetApCommand),
    Pgn130850::SimnetEvent(Pgn130850SimnetEvent),
    Pgn130851::SimnetApCommandReplyChangeCourse(Pgn130851SimnetApCommandReplyChangeCourse),
    Pgn130851::SimnetApCommandReply(Pgn130851SimnetApCommandReply),
    Pgn130856::SimnetAlarmMessage(Pgn130856SimnetAlarmMessage),
    Pgn130860::SimnetApUnknown4(Pgn130860SimnetApUnknown4),
    Pgn130880::AirmarAdditionalWeatherData(Pgn130880AirmarAdditionalWeatherData),
    Pgn130881::AirmarHeaterControl(Pgn130881AirmarHeaterControl),
    Pgn130900::XantrexAcStatus(Pgn130900XantrexAcStatus),
    Pgn130910::XantrexDcSourceConfigurationStatus(Pgn130910XantrexDcSourceConfigurationStatus),
    Pgn130911::XantrexAcOutputConfigurationStatus(Pgn130911XantrexAcOutputConfigurationStatus),
    Pgn130912::XantrexChargerConfigurationStatus(Pgn130912XantrexChargerConfigurationStatus),
    Pgn130913::XantrexAcInputConfigurationStatus(Pgn130913XantrexAcInputConfigurationStatus),
    Pgn130918::SeatalkRouteInformation(Pgn130918SeatalkRouteInformation),
    Pgn130921::CarlingBreakerStatusAndConfiguration(Pgn130921CarlingBreakerStatusAndConfiguration),
    Pgn130939::LumishoreLightControl(Pgn130939LumishoreLightControl),
    Pgn130944::AirmarPost(Pgn130944AirmarPost),
    Pgn130945::YamahaEngineData(Pgn130945YamahaEngineData),
    Pgn130946::YamahaEngineData2(Pgn130946YamahaEngineData2),
    Pgn130947::YamahaEngineData3(Pgn130947YamahaEngineData3),
    Pgn130951::YamahaEngineData4(Pgn130951YamahaEngineData4),
    Pgn131008::YamahaEngineData5(Pgn131008YamahaEngineData5),
    Pgn131011::YamahaEngineData6(Pgn131011YamahaEngineData6),
    Pgn131012::YamahaEngineData7(Pgn131012YamahaEngineData7),
}
