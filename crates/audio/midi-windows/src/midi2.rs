// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The parts of the Windows MIDI Services API used here, declared by hand.
//!
//! Declared from Microsoft's MIT-licensed interface definitions, Copyright (c) Microsoft
//! Corporation: <https://github.com/microsoft/MIDI>, commit
//! `5c602cf0952063749d8c4d2816f302271b4e647f`, under `src/in-box/Client/WinRT/`; ids from
//! `src/in-box/Inc/midi_sdk_idl_defs.h`. No tool generated this. Slots are in declaration
//! order, up to the last one used. A slot without parameters that is marked unused only holds
//! its place and must never be called. Strings are passed in as borrowed `HSTRING` handles.
#![allow(non_snake_case, dead_code)]
#![allow(clippy::too_many_arguments)] // constructors have as many as Microsoft gave them

use std::ffi::c_void;

use windows_core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, interface};

/// The slots of `IInspectable`, which every Windows Runtime interface starts with. Declared
/// again because `windows_core::IInspectable` cannot be a parent in `interface`.
#[interface("af86e2e0-b12d-4c6a-9c5a-d7aa65101e90")]
pub(crate) unsafe trait IWinRt: IUnknown {
    fn GetIids(&self) -> HRESULT; // unused
    fn GetRuntimeClassName(&self) -> HRESULT; // unused
    fn GetTrustLevel(&self) -> HRESULT; // unused
}

/// Marks an object that any thread may call directly.
#[interface("94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90")]
pub(crate) unsafe trait IAgileObject: IUnknown {}

/// `core/MidiApi.idl`.
#[interface("8087b303-0519-c0de-31d1-ee0010000000")]
pub(crate) unsafe trait IMidiApiStatics: IWinRt {
    pub fn EnsureServiceAvailable(&self, available: *mut bool) -> HRESULT;
}

/// `core/MidiSession.idl`, the static members.
#[interface("8087b303-0519-c0de-31d1-ee0010009000")]
pub(crate) unsafe trait IMidiSessionStatics: IWinRt {
    pub fn Create(&self, name: *mut c_void, session: *mut Option<IMidiSession>) -> HRESULT;
}

/// `core/MidiSession.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0010009000")]
pub(crate) unsafe trait IMidiSession: IWinRt {
    fn get_SessionId(&self) -> HRESULT; // unused
    fn get_Name(&self) -> HRESULT; // unused
    fn get_IsOpen(&self) -> HRESULT; // unused
    fn get_Connections(&self) -> HRESULT; // unused
    pub fn CreateEndpointConnection(
        &self,
        endpoint: *mut c_void,
        connection: *mut Option<IMidiEndpointConnection>,
    ) -> HRESULT;
    fn CreateEndpointConnectionWithSettings(&self) -> HRESULT; // unused
    pub fn DisconnectEndpointConnection(&self, connection: GUID) -> HRESULT;
}

/// `core/MidiEndpointConnection.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0010006000")]
pub(crate) unsafe trait IMidiEndpointConnection: IWinRt {
    fn get_LogMessageDataValidationErrorDetails(&self) -> HRESULT; // unused
    fn put_LogMessageDataValidationErrorDetails(&self) -> HRESULT; // unused
    pub fn Open(&self, opened: *mut bool) -> HRESULT;
    fn get_MessageProcessingPlugins(&self) -> HRESULT; // unused
    pub fn AddMessageProcessingPlugin(&self, plugin: *mut c_void, result: *mut i32) -> HRESULT;
}

/// `core/IMidiEndpointConnectionSource.idl`.
#[interface("8087b303-0519-c0de-31d1-cc001000f030")]
pub(crate) unsafe trait IMidiEndpointConnectionSource: IWinRt {
    fn add_EndpointDeviceDisconnected(&self) -> HRESULT; // unused
    fn remove_EndpointDeviceDisconnected(&self) -> HRESULT; // unused
    fn add_EndpointDeviceReconnected(&self) -> HRESULT; // unused
    fn remove_EndpointDeviceReconnected(&self) -> HRESULT; // unused
    fn get_Tag(&self) -> HRESULT; // unused
    fn put_Tag(&self) -> HRESULT; // unused
    pub fn get_ConnectionId(&self, id: *mut GUID) -> HRESULT;
}

/// `core/MidiClock.idl`.
#[interface("8087b303-0519-c0de-31d1-ee0010004000")]
pub(crate) unsafe trait IMidiClockStatics: IWinRt {
    fn get_Now(&self) -> HRESULT; // unused
    pub fn get_TimestampConstantSendImmediately(&self, value: *mut u64) -> HRESULT;
    fn get_TimestampConstantMessageQueueMaximumFutureTicks(&self) -> HRESULT; // unused
    pub fn get_TimestampFrequency(&self, ticks_per_second: *mut u64) -> HRESULT;
}

/// `core/MidiGroup.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0010002000")]
pub(crate) unsafe trait IMidiGroup: IWinRt {
    pub fn get_Index(&self, index: *mut u8) -> HRESULT;
}

/// `core/MidiEndpointDeviceInformation.idl`, the static members.
#[interface("8087b303-0519-c0de-31d1-ee004000a000")]
pub(crate) unsafe trait IMidiEndpointDeviceInformationStatics: IWinRt {
    pub fn CreateFromEndpointDeviceId(
        &self,
        id: *mut c_void,
        info: *mut Option<IMidiEndpointDeviceInformation>,
    ) -> HRESULT;
    fn FindAll(&self) -> HRESULT; // unused
    fn FindAllSorted(&self) -> HRESULT; // unused
    pub fn FindAllFiltered(
        &self,
        sort: i32,
        filters: u32,
        found: *mut Option<IVectorView>,
    ) -> HRESULT;
}

/// `core/MidiEndpointDeviceInformation.idl`.
#[interface("8087b303-0519-c0de-31d1-dd004000a000")]
pub(crate) unsafe trait IMidiEndpointDeviceInformation: IWinRt {
    pub fn get_EndpointDeviceId(&self, id: *mut HSTRING) -> HRESULT;
    pub fn get_Name(&self, name: *mut HSTRING) -> HRESULT;
    fn get_ContainerId(&self) -> HRESULT; // unused
    fn get_DeviceInstanceId(&self) -> HRESULT; // unused
    fn get_EndpointPurpose(&self) -> HRESULT; // unused
    pub fn GetDeclaredEndpointInfo(&self, info: *mut Option<IMidiDeclaredEndpointInfo>) -> HRESULT;
    fn get_DeclaredEndpointInfoLastUpdateTime(&self) -> HRESULT; // unused
    pub fn GetDeclaredDeviceIdentity(
        &self,
        identity: *mut Option<IMidiDeclaredDeviceIdentity>,
    ) -> HRESULT;
    fn get_DeclaredDeviceIdentityLastUpdateTime(&self) -> HRESULT; // unused
    pub fn GetDeclaredStreamConfiguration(
        &self,
        configuration: *mut Option<IMidiDeclaredStreamConfiguration>,
    ) -> HRESULT;
    fn get_DeclaredStreamConfigurationLastUpdateTime(&self) -> HRESULT; // unused
    pub fn GetDeclaredFunctionBlocks(&self, blocks: *mut Option<IVectorView>) -> HRESULT;
    fn get_DeclaredFunctionBlocksLastUpdateTime(&self) -> HRESULT; // unused
    pub fn GetGroupTerminalBlocks(&self, blocks: *mut Option<IVectorView>) -> HRESULT;
}

/// `core/MidiFunctionBlock.idl`.
#[interface("8087b303-0519-c0de-31d1-dd004000f000")]
pub(crate) unsafe trait IMidiFunctionBlock: IWinRt {
    fn get_IsReadOnly(&self) -> HRESULT; // unused
    fn get_Number(&self) -> HRESULT; // unused
    pub fn put_Number(&self, number: u8) -> HRESULT;
    pub fn get_Name(&self, name: *mut HSTRING) -> HRESULT;
    pub fn put_Name(&self, name: *mut c_void) -> HRESULT;
    pub fn get_IsActive(&self, active: *mut bool) -> HRESULT;
    pub fn put_IsActive(&self, active: bool) -> HRESULT;
    pub fn get_Direction(&self, direction: *mut i32) -> HRESULT;
    pub fn put_Direction(&self, direction: i32) -> HRESULT;
    fn get_UIHint(&self) -> HRESULT; // unused
    pub fn put_UIHint(&self, hint: i32) -> HRESULT;
    fn get_RepresentsMidi10Connection(&self) -> HRESULT; // unused
    pub fn put_RepresentsMidi10Connection(&self, kind: i32) -> HRESULT;
    pub fn get_FirstGroup(&self, group: *mut Option<IMidiGroup>) -> HRESULT;
    pub fn put_FirstGroup(&self, group: *mut c_void) -> HRESULT;
    pub fn get_GroupCount(&self, count: *mut u8) -> HRESULT;
    pub fn put_GroupCount(&self, count: u8) -> HRESULT;
}

/// `core/MidiGroupTerminalBlock.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0040010000")]
pub(crate) unsafe trait IMidiGroupTerminalBlock: IWinRt {
    fn get_Number(&self) -> HRESULT; // unused
    pub fn get_Name(&self, name: *mut HSTRING) -> HRESULT;
    pub fn get_Direction(&self, direction: *mut i32) -> HRESULT;
    fn get_Protocol(&self) -> HRESULT; // unused
    pub fn get_FirstGroup(&self, group: *mut Option<IMidiGroup>) -> HRESULT;
    pub fn get_GroupCount(&self, count: *mut u8) -> HRESULT;
}

/// `core/MidiEndpointDeviceWatcher.idl`, the static members.
#[interface("8087b303-0519-c0de-31d1-ee004000e000")]
pub(crate) unsafe trait IMidiEndpointDeviceWatcherStatics: IWinRt {
    fn Create(&self) -> HRESULT; // unused
    pub fn CreateFiltered(
        &self,
        filters: u32,
        watcher: *mut Option<IMidiEndpointDeviceWatcher>,
    ) -> HRESULT;
}

/// `core/MidiEndpointDeviceWatcher.idl`.
#[interface("8087b303-0519-c0de-31d1-dd004000e000")]
pub(crate) unsafe trait IMidiEndpointDeviceWatcher: IWinRt {
    pub fn Start(&self) -> HRESULT;
    pub fn Stop(&self) -> HRESULT;
    fn get_EnumeratedEndpointDevices(&self) -> HRESULT; // unused
    fn get_Status(&self) -> HRESULT; // unused
    pub fn add_Added(&self, handler: *mut c_void, token: *mut i64) -> HRESULT;
    pub fn remove_Added(&self, token: i64) -> HRESULT;
    pub fn add_Removed(&self, handler: *mut c_void, token: *mut i64) -> HRESULT;
    pub fn remove_Removed(&self, token: i64) -> HRESULT;
    pub fn add_Updated(&self, handler: *mut c_void, token: *mut i64) -> HRESULT;
    pub fn remove_Updated(&self, token: i64) -> HRESULT;
}

/// `com-extensions-idl/WindowsMidiServicesAppSdkComExtensions.idl`.
#[interface("8087b303-0519-31d1-31d1-000000000010")]
pub(crate) unsafe trait IMidiEndpointConnectionMessagesReceivedCallback:
    IUnknown
{
    pub fn MessagesReceived(
        &self,
        session: GUID,
        connection: GUID,
        timestamp: u64,
        word_count: u32,
        words: *const u32,
    ) -> HRESULT;
}

/// `com-extensions-idl/WindowsMidiServicesAppSdkComExtensions.idl`.
#[interface("8087b303-0519-31d1-31d1-000000000020")]
pub(crate) unsafe trait IMidiEndpointConnectionRaw: IUnknown {
    pub fn GetSupportedMaxMidiWordsPerTransmission(&self) -> u32;
    fn ValidateBufferHasOnlyCompleteUmps(&self) -> HRESULT; // unused
    pub fn SendMidiMessagesRaw(
        &self,
        timestamp: u64,
        word_count: u32,
        words: *const u32,
    ) -> HRESULT;
    pub fn SetMessagesReceivedCallback(&self, callback: *mut c_void) -> HRESULT;
    pub fn RemoveMessagesReceivedCallback(&self) -> HRESULT;
}

/// `Windows.Foundation.IClosable`.
#[interface("30d5a829-7fa4-4026-83bb-d75bae4ea99e")]
pub(crate) unsafe trait IClosable: IWinRt {
    pub fn Close(&self) -> HRESULT;
}

/// `Windows.Foundation.Collections.IVectorView<T>` for any class `T`. The id is the generic one, so
/// this must not be queried for, only received.
#[interface("bbe1fa4c-b0e3-4583-baef-1f1b2e483e56")]
pub(crate) unsafe trait IVectorView: IWinRt {
    pub fn GetAt(&self, index: u32, item: *mut *mut c_void) -> HRESULT;
    pub fn get_Size(&self, size: *mut u32) -> HRESULT;
}

/// `core/MidiGroup.idl`, the constructors.
#[interface("8087b303-0519-c0de-31d1-ff0010002000")]
pub(crate) unsafe trait IMidiGroupFactory: IWinRt {
    pub fn CreateInstance(&self, index: u8, group: *mut Option<IMidiGroup>) -> HRESULT;
}

/// `core/MidiDeclaredEndpointInfo.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0040012000")]
pub(crate) unsafe trait IMidiDeclaredEndpointInfo: IWinRt {
    fn get_IsReadOnly(&self) -> HRESULT; // unused
    fn get_Name(&self) -> HRESULT; // unused
    fn put_Name(&self) -> HRESULT; // unused
    pub fn get_ProductInstanceId(&self, id: *mut HSTRING) -> HRESULT;
    fn put_ProductInstanceId(&self) -> HRESULT; // unused
    fn get_SupportsMidi10Protocol(&self) -> HRESULT; // unused
    fn put_SupportsMidi10Protocol(&self) -> HRESULT; // unused
    pub fn get_SupportsMidi20Protocol(&self, supported: *mut bool) -> HRESULT;
    fn put_SupportsMidi20Protocol(&self) -> HRESULT; // unused
    fn get_SupportsReceivingJitterReductionTimestamps(&self) -> HRESULT; // unused
    fn put_SupportsReceivingJitterReductionTimestamps(&self) -> HRESULT; // unused
    fn get_SupportsSendingJitterReductionTimestamps(&self) -> HRESULT; // unused
    fn put_SupportsSendingJitterReductionTimestamps(&self) -> HRESULT; // unused
    pub fn get_HasStaticFunctionBlocks(&self, is_static: *mut bool) -> HRESULT;
    fn put_HasStaticFunctionBlocks(&self) -> HRESULT; // unused
    fn get_DeclaredFunctionBlockCount(&self) -> HRESULT; // unused
    fn put_DeclaredFunctionBlockCount(&self) -> HRESULT; // unused
    pub fn get_SpecificationVersionMajor(&self, major: *mut u8) -> HRESULT;
}

/// `core/MidiDeclaredEndpointInfo.idl`, the constructors.
#[interface("8087b303-0519-c0de-31d1-ff0040012000")]
pub(crate) unsafe trait IMidiDeclaredEndpointInfoFactory: IWinRt {
    pub fn CreateInstance(
        &self,
        name: *mut c_void,
        product_instance_id: *mut c_void,
        midi1: bool,
        midi2: bool,
        receives_timestamps: bool,
        sends_timestamps: bool,
        static_blocks: bool,
        block_count: u8,
        version_major: u8,
        version_minor: u8,
        info: *mut Option<IMidiDeclaredEndpointInfo>,
    ) -> HRESULT;
}

/// `core/MidiDeclaredDeviceIdentity.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0040011000")]
pub(crate) unsafe trait IMidiDeclaredDeviceIdentity: IWinRt {
    fn get_IsReadOnly(&self) -> HRESULT; // unused
    pub fn get_SystemExclusiveId(&self, len: *mut u32, bytes: *mut *mut u8) -> HRESULT;
    fn SetSystemExclusiveId(&self) -> HRESULT; // unused
    pub fn get_DeviceFamilyLsb(&self, byte: *mut u8) -> HRESULT;
    pub fn get_DeviceFamilyMsb(&self, byte: *mut u8) -> HRESULT;
    fn SetDeviceFamily(&self) -> HRESULT; // unused
    pub fn get_DeviceFamilyModelNumberLsb(&self, byte: *mut u8) -> HRESULT;
    pub fn get_DeviceFamilyModelNumberMsb(&self, byte: *mut u8) -> HRESULT;
    fn SetDeviceFamilyModelNumber(&self) -> HRESULT; // unused
    pub fn get_SoftwareRevisionLevel(&self, len: *mut u32, bytes: *mut *mut u8) -> HRESULT;
}

/// `core/MidiDeclaredDeviceIdentity.idl`, the constructors.
#[interface("8087b303-0519-c0de-31d1-ff0040011000")]
pub(crate) unsafe trait IMidiDeclaredDeviceIdentityFactory: IWinRt {
    pub fn CreateInstance(
        &self,
        id1: u8,
        id2: u8,
        id3: u8,
        family_lsb: u8,
        family_msb: u8,
        model_lsb: u8,
        model_msb: u8,
        revision1: u8,
        revision2: u8,
        revision3: u8,
        revision4: u8,
        identity: *mut Option<IMidiDeclaredDeviceIdentity>,
    ) -> HRESULT;
}

/// `core/MidiDeclaredStreamConfiguration.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0040013000")]
pub(crate) unsafe trait IMidiDeclaredStreamConfiguration: IWinRt {
    fn get_IsReadOnly(&self) -> HRESULT; // unused
    pub fn get_Protocol(&self, protocol: *mut i32) -> HRESULT;
}

/// `core/IMidiMessageReceivedEventSource.idl`.
#[interface("8087b303-0519-c0de-31d1-cc001000f050")]
pub(crate) unsafe trait IMidiMessageReceivedEventSource: IWinRt {
    pub fn add_MessageReceived(&self, handler: *mut c_void, token: *mut i64) -> HRESULT;
    pub fn remove_MessageReceived(&self, token: i64) -> HRESULT;
}

/// `core/MidiMessageReceivedEventArgs.idl`.
#[interface("8087b303-0519-c0de-31d1-dd0010008000")]
pub(crate) unsafe trait IMidiMessageReceivedEventArgs: IWinRt {
    pub fn get_Timestamp(&self, ticks: *mut u64) -> HRESULT;
    fn get_PacketType(&self) -> HRESULT; // unused
    fn get_MessageType(&self) -> HRESULT; // unused
    fn PeekFirstWord(&self) -> HRESULT; // unused
    fn GetMessagePacket(&self) -> HRESULT; // unused
    pub fn FillWords(
        &self,
        word0: *mut u32,
        word1: *mut u32,
        word2: *mut u32,
        word3: *mut u32,
        count: *mut u8,
    ) -> HRESULT;
}

/// `core/MidiVirtualDeviceCreationConfig.idl`.
#[interface("8087b303-0519-c0de-31d1-dd00f0403000")]
pub(crate) unsafe trait IMidiVirtualDeviceCreationConfig: IWinRt {
    fn get_Name(&self) -> HRESULT; // unused
    fn put_Name(&self) -> HRESULT; // unused
    fn get_Description(&self) -> HRESULT; // unused
    fn put_Description(&self) -> HRESULT; // unused
    fn get_Manufacturer(&self) -> HRESULT; // unused
    fn put_Manufacturer(&self) -> HRESULT; // unused
    fn get_CreateOnlyUmpEndpoints(&self) -> HRESULT; // unused
    fn put_CreateOnlyUmpEndpoints(&self) -> HRESULT; // unused
    pub fn get_AssociationId(&self, id: *mut GUID) -> HRESULT;
    fn get_DeclaredDeviceIdentity(&self) -> HRESULT; // unused
    fn put_DeclaredDeviceIdentity(&self) -> HRESULT; // unused
    fn get_DeclaredEndpointInfo(&self) -> HRESULT; // unused
    fn put_DeclaredEndpointInfo(&self) -> HRESULT; // unused
    fn get_UserSuppliedInfo(&self) -> HRESULT; // unused
    fn put_UserSuppliedInfo(&self) -> HRESULT; // unused
    pub fn get_FunctionBlocks(&self, blocks: *mut Option<IVector>) -> HRESULT;
}

/// `core/MidiVirtualDeviceCreationConfig.idl`, the constructors.
#[interface("8087b303-0519-c0de-31d1-ff00f0403000")]
pub(crate) unsafe trait IMidiVirtualDeviceCreationConfigFactory: IWinRt {
    fn CreateInstance(&self) -> HRESULT; // unused
    pub fn CreateInstanceWithIdentity(
        &self,
        name: *mut c_void,
        description: *mut c_void,
        manufacturer: *mut c_void,
        info: *mut c_void,
        identity: *mut c_void,
        config: *mut Option<IMidiVirtualDeviceCreationConfig>,
    ) -> HRESULT;
}

/// `core/MidiVirtualDeviceManager.idl`, the static members.
#[interface("8087b303-0519-c0de-31d1-ee00f0404000")]
pub(crate) unsafe trait IMidiVirtualDeviceManagerStatics: IWinRt {
    pub fn get_IsTransportAvailable(&self, available: *mut bool) -> HRESULT;
    fn get_TransportId(&self) -> HRESULT; // unused
    pub fn CreateVirtualDevice(
        &self,
        config: *mut c_void,
        device: *mut Option<IMidiVirtualDevice>,
    ) -> HRESULT;
    pub fn GetAssociatedClientEndpointDeviceId(
        &self,
        association: GUID,
        id: *mut HSTRING,
    ) -> HRESULT;
}

/// `core/MidiVirtualDevice.idl`.
#[interface("8087b303-0519-c0de-31d1-dd00f0402000")]
pub(crate) unsafe trait IMidiVirtualDevice: IWinRt {
    pub fn get_DeviceEndpointDeviceId(&self, id: *mut HSTRING) -> HRESULT;
    fn get_AssociationId(&self) -> HRESULT; // unused
    fn get_FunctionBlocks(&self) -> HRESULT; // unused
    fn UpdateFunctionBlock(&self) -> HRESULT; // unused
    fn UpdateEndpointName(&self) -> HRESULT; // unused
    fn get_IsClientEndpointInUse(&self) -> HRESULT; // unused
    fn get_CapabilityInquiry(&self) -> HRESULT; // unused
    fn get_SuppressHandledMessages(&self) -> HRESULT; // unused
    fn put_SuppressHandledMessages(&self) -> HRESULT; // unused
    pub fn add_StreamConfigRequestReceived(&self, handler: *mut c_void, token: *mut i64)
    -> HRESULT;
    pub fn remove_StreamConfigRequestReceived(&self, token: i64) -> HRESULT;
}

/// `IActivationFactory`, which makes objects whose constructor has no parameters.
#[interface("00000035-0000-0000-c000-000000000046")]
pub(crate) unsafe trait IActivationFactory: IWinRt {
    pub fn ActivateInstance(&self, object: *mut *mut c_void) -> HRESULT;
}

/// `Windows.Foundation.Collections.IVector<T>`, with the generic id as for [`IVectorView`].
#[interface("913337e9-11a1-4345-a3a2-4e7f956e222d")]
pub(crate) unsafe trait IVector: IWinRt {
    fn GetAt(&self) -> HRESULT; // unused
    fn get_Size(&self) -> HRESULT; // unused
    fn GetView(&self) -> HRESULT; // unused
    fn IndexOf(&self) -> HRESULT; // unused
    fn SetAt(&self) -> HRESULT; // unused
    fn InsertAt(&self) -> HRESULT; // unused
    fn RemoveAt(&self) -> HRESULT; // unused
    pub fn Append(&self, item: *mut c_void) -> HRESULT;
}

/// `core/IMidiEndpointMessageProcessingPlugin.idl`. Only passed on, so it has no members here.
#[interface("8087b303-0519-c0de-31d1-cc001000f040")]
pub(crate) unsafe trait IMidiEndpointMessageProcessingPlugin: IWinRt {}

// The handlers of events: `Windows.Foundation.TypedEventHandler<A, B>`, whose id
// is a hash of its own and those of `A` and `B`. The tests work them out again.

/// The handler of `Added`.
#[interface("2090c2dd-1b17-5081-a8ec-58b12025b6ab")]
pub(crate) unsafe trait IAddedHandler: IUnknown {
    pub fn Invoke(&self, watcher: *mut c_void, args: *mut c_void) -> HRESULT;
}

/// The handler of `Removed`.
#[interface("ee9233ba-4709-5ca2-9d27-4ccf5fd7c174")]
pub(crate) unsafe trait IRemovedHandler: IUnknown {
    pub fn Invoke(&self, watcher: *mut c_void, args: *mut c_void) -> HRESULT;
}

/// The handler of `Updated`.
#[interface("881e20fa-5e00-5d6c-b3af-214dd9d8b777")]
pub(crate) unsafe trait IUpdatedHandler: IUnknown {
    pub fn Invoke(&self, watcher: *mut c_void, args: *mut c_void) -> HRESULT;
}

/// The handler of `MessageReceived` of `IMidiMessageReceivedEventSource`.
#[interface("3c0d41fa-1439-538f-b525-c8767aae16a6")]
pub(crate) unsafe trait IMessageReceivedHandler: IUnknown {
    pub fn Invoke(&self, sender: *mut c_void, args: *mut c_void) -> HRESULT;
}

/// The handler of `StreamConfigRequestReceived` of `IMidiVirtualDevice`.
#[interface("b7fb7a08-a7f6-53b2-aee6-9e82da5ed2a3")]
pub(crate) unsafe trait IStreamConfigRequestHandler: IUnknown {
    pub fn Invoke(&self, sender: *mut c_void, args: *mut c_void) -> HRESULT;
}

#[cfg(test)]
#[path = "tests/midi2.rs"]
mod tests;
