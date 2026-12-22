// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: the hand-made declarations against the order of the members in Microsoft's IDL files, one
//! test for each interface. Each list was read from the IDL, not from the declarations.
//! Overloads have the names used here, properties `get_` and `put_`, events `add_` and `remove_`.

use std::mem::offset_of;

use windows_core::imp::ConstBuffer;
use windows_core::{GUID, Interface};

use super::*;

/// Slots of `IUnknown`, and of `IInspectable` with them.
const COM: usize = 3;
const WINRT: usize = 6;

/// Checks where the members in use are, given the first slot after the inherited ones.
fn check(first: usize, idl: &str, used: &[(&str, usize)]) {
    for (name, offset) in used {
        let index = idl.split_whitespace().position(|n| n == *name);
        let slot = first + index.unwrap_or_else(|| panic!("{name} is not in the IDL"));
        assert_eq!(*offset, slot * size_of::<usize>(), "{name}");
    }
}

#[test]
fn b3_slots_of_inspectable() {
    let end = size_of::<IWinRt_Vtbl>();
    assert_eq!(end, WINRT * size_of::<usize>());
    assert_eq!(IWinRt::IID, windows_core::IInspectable::IID);
}

#[test]
fn b3_slots_of_midi_api_statics() {
    check(
        WINRT,
        "EnsureServiceAvailable",
        &[(
            "EnsureServiceAvailable",
            offset_of!(IMidiApiStatics_Vtbl, EnsureServiceAvailable),
        )],
    );
}

#[test]
fn b3_slots_of_midi_session_statics() {
    check(
        WINRT,
        "Create",
        &[("Create", offset_of!(IMidiSessionStatics_Vtbl, Create))],
    );
}

#[test]
fn b3_slots_of_midi_session() {
    check(
        WINRT,
        "get_SessionId get_Name get_IsOpen get_Connections CreateEndpointConnection \
         CreateEndpointConnectionWithSettings DisconnectEndpointConnection",
        &[
            (
                "CreateEndpointConnection",
                offset_of!(IMidiSession_Vtbl, CreateEndpointConnection),
            ),
            (
                "DisconnectEndpointConnection",
                offset_of!(IMidiSession_Vtbl, DisconnectEndpointConnection),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_connection() {
    check(
        WINRT,
        "get_LogMessageDataValidationErrorDetails put_LogMessageDataValidationErrorDetails \
         Open",
        &[("Open", offset_of!(IMidiEndpointConnection_Vtbl, Open))],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_connection_source() {
    check(
        WINRT,
        "add_EndpointDeviceDisconnected remove_EndpointDeviceDisconnected \
         add_EndpointDeviceReconnected remove_EndpointDeviceReconnected get_Tag put_Tag \
         get_ConnectionId",
        &[(
            "get_ConnectionId",
            offset_of!(IMidiEndpointConnectionSource_Vtbl, get_ConnectionId),
        )],
    );
}

#[test]
fn b3_slots_of_midi_clock_statics() {
    check(
        WINRT,
        "get_Now get_TimestampConstantSendImmediately \
         get_TimestampConstantMessageQueueMaximumFutureTicks get_TimestampFrequency",
        &[
            (
                "get_TimestampConstantSendImmediately",
                offset_of!(IMidiClockStatics_Vtbl, get_TimestampConstantSendImmediately),
            ),
            (
                "get_TimestampFrequency",
                offset_of!(IMidiClockStatics_Vtbl, get_TimestampFrequency),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_group() {
    check(
        WINRT,
        "get_Index",
        &[("get_Index", offset_of!(IMidiGroup_Vtbl, get_Index))],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_device_information_statics() {
    check(
        WINRT,
        "CreateFromEndpointDeviceId FindAll FindAllSorted FindAllFiltered",
        &[(
            "FindAllFiltered",
            offset_of!(IMidiEndpointDeviceInformationStatics_Vtbl, FindAllFiltered),
        )],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_device_information() {
    check(
        WINRT,
        "get_EndpointDeviceId get_Name get_ContainerId get_DeviceInstanceId \
         get_EndpointPurpose GetDeclaredEndpointInfo get_DeclaredEndpointInfoLastUpdateTime \
         GetDeclaredDeviceIdentity get_DeclaredDeviceIdentityLastUpdateTime \
         GetDeclaredStreamConfiguration get_DeclaredStreamConfigurationLastUpdateTime \
         GetDeclaredFunctionBlocks get_DeclaredFunctionBlocksLastUpdateTime \
         GetGroupTerminalBlocks",
        &[
            (
                "get_EndpointDeviceId",
                offset_of!(IMidiEndpointDeviceInformation_Vtbl, get_EndpointDeviceId),
            ),
            (
                "get_Name",
                offset_of!(IMidiEndpointDeviceInformation_Vtbl, get_Name),
            ),
            (
                "GetDeclaredFunctionBlocks",
                offset_of!(
                    IMidiEndpointDeviceInformation_Vtbl,
                    GetDeclaredFunctionBlocks
                ),
            ),
            (
                "GetGroupTerminalBlocks",
                offset_of!(IMidiEndpointDeviceInformation_Vtbl, GetGroupTerminalBlocks),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_function_block() {
    check(
        WINRT,
        "get_IsReadOnly get_Number put_Number get_Name put_Name get_IsActive put_IsActive \
         get_Direction put_Direction get_UIHint put_UIHint get_RepresentsMidi10Connection \
         put_RepresentsMidi10Connection get_FirstGroup put_FirstGroup get_GroupCount",
        &[
            ("get_Name", offset_of!(IMidiFunctionBlock_Vtbl, get_Name)),
            (
                "get_IsActive",
                offset_of!(IMidiFunctionBlock_Vtbl, get_IsActive),
            ),
            (
                "get_Direction",
                offset_of!(IMidiFunctionBlock_Vtbl, get_Direction),
            ),
            (
                "get_FirstGroup",
                offset_of!(IMidiFunctionBlock_Vtbl, get_FirstGroup),
            ),
            (
                "get_GroupCount",
                offset_of!(IMidiFunctionBlock_Vtbl, get_GroupCount),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_group_terminal_block() {
    check(
        WINRT,
        "get_Number get_Name get_Direction get_Protocol get_FirstGroup get_GroupCount",
        &[
            (
                "get_Name",
                offset_of!(IMidiGroupTerminalBlock_Vtbl, get_Name),
            ),
            (
                "get_Direction",
                offset_of!(IMidiGroupTerminalBlock_Vtbl, get_Direction),
            ),
            (
                "get_FirstGroup",
                offset_of!(IMidiGroupTerminalBlock_Vtbl, get_FirstGroup),
            ),
            (
                "get_GroupCount",
                offset_of!(IMidiGroupTerminalBlock_Vtbl, get_GroupCount),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_device_watcher_statics() {
    check(
        WINRT,
        "Create CreateFiltered",
        &[(
            "CreateFiltered",
            offset_of!(IMidiEndpointDeviceWatcherStatics_Vtbl, CreateFiltered),
        )],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_device_watcher() {
    check(
        WINRT,
        "Start Stop get_EnumeratedEndpointDevices get_Status add_Added remove_Added \
         add_Removed remove_Removed add_Updated remove_Updated",
        &[
            ("Start", offset_of!(IMidiEndpointDeviceWatcher_Vtbl, Start)),
            ("Stop", offset_of!(IMidiEndpointDeviceWatcher_Vtbl, Stop)),
            (
                "add_Added",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, add_Added),
            ),
            (
                "remove_Added",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, remove_Added),
            ),
            (
                "add_Removed",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, add_Removed),
            ),
            (
                "remove_Removed",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, remove_Removed),
            ),
            (
                "add_Updated",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, add_Updated),
            ),
            (
                "remove_Updated",
                offset_of!(IMidiEndpointDeviceWatcher_Vtbl, remove_Updated),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_connection_messages_received_callback() {
    check(
        COM,
        "MessagesReceived",
        &[(
            "MessagesReceived",
            offset_of!(
                IMidiEndpointConnectionMessagesReceivedCallback_Vtbl,
                MessagesReceived
            ),
        )],
    );
}

#[test]
fn b3_slots_of_midi_endpoint_connection_raw() {
    check(
        COM,
        "GetSupportedMaxMidiWordsPerTransmission ValidateBufferHasOnlyCompleteUmps \
         SendMidiMessagesRaw SetMessagesReceivedCallback RemoveMessagesReceivedCallback",
        &[
            (
                "GetSupportedMaxMidiWordsPerTransmission",
                offset_of!(
                    IMidiEndpointConnectionRaw_Vtbl,
                    GetSupportedMaxMidiWordsPerTransmission
                ),
            ),
            (
                "SendMidiMessagesRaw",
                offset_of!(IMidiEndpointConnectionRaw_Vtbl, SendMidiMessagesRaw),
            ),
            (
                "SetMessagesReceivedCallback",
                offset_of!(IMidiEndpointConnectionRaw_Vtbl, SetMessagesReceivedCallback),
            ),
            (
                "RemoveMessagesReceivedCallback",
                offset_of!(
                    IMidiEndpointConnectionRaw_Vtbl,
                    RemoveMessagesReceivedCallback
                ),
            ),
        ],
    );
}

#[test]
fn b3_slots_of_closable() {
    check(
        WINRT,
        "Close",
        &[("Close", offset_of!(IClosable_Vtbl, Close))],
    );
}

#[test]
fn b3_slots_of_vector_view() {
    check(
        WINRT,
        "GetAt get_Size",
        &[
            ("GetAt", offset_of!(IVectorView_Vtbl, GetAt)),
            ("get_Size", offset_of!(IVectorView_Vtbl, get_Size)),
        ],
    );
}

#[test]
fn b3_event_handler_ids_follow_from_their_type_arguments() {
    const PREFIX: &str = "Windows.Devices.Midi2.Enumeration.MidiEndpointDevice";
    let handler = |event: &str, id: &str| {
        let signature = format!(
            "pinterface({{9de1c534-6ae1-11e0-84e1-18a905bcc53f}};\
             rc({PREFIX}Watcher;{{8087b303-0519-c0de-31d1-dd004000e000}});\
             rc({PREFIX}Information{event}EventArgs;{{8087b303-0519-c0de-31d1-{id}}}))"
        );
        GUID::from_signature(ConstBuffer::from_slice(signature.as_bytes()))
    };
    assert_eq!(IAddedHandler::IID, handler("Added", "dd004000b000"));
    assert_eq!(IRemovedHandler::IID, handler("Removed", "dd004000c000"));
    assert_eq!(IUpdatedHandler::IID, handler("Updated", "dd004000d000"));
}
