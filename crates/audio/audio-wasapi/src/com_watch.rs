// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The endpoint notification client Windows calls.

use syrp_device_api::DeviceId;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole, IMMDeviceEnumerator,
    IMMNotificationClient, IMMNotificationClient_Impl, eConsole, eRender,
};
use windows::core::{PCWSTR, Result, implement};

use crate::WasapiError;
use crate::com::{enumerator, failed};
use crate::watch::{EndpointEvent, Listener};

/// Queues what Windows reports. Its methods run on a system thread and never block.
#[implement(IMMNotificationClient)]
struct Client(Listener);

impl Client {
    fn tell(&self, id: &PCWSTR, event: impl FnOnce(DeviceId) -> EndpointEvent) {
        if id.is_null() {
            return;
        }
        // SAFETY: `id` is non-null, and Windows passes a NUL-terminated string that stays
        // valid until the notification method returns.
        let id = String::from_utf16_lossy(unsafe { id.as_wide() });
        self.0.tell(event(DeviceId::new(id)));
    }
}

impl IMMNotificationClient_Impl for Client_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, state: DEVICE_STATE) -> Result<()> {
        if state == DEVICE_STATE_ACTIVE {
            self.tell(id, EndpointEvent::Active);
        } else {
            self.tell(id, EndpointEvent::Gone);
        }
        Ok(())
    }

    fn OnDeviceAdded(&self, id: &PCWSTR) -> Result<()> {
        self.tell(id, EndpointEvent::Appeared);
        Ok(())
    }

    fn OnDeviceRemoved(&self, id: &PCWSTR) -> Result<()> {
        self.tell(id, EndpointEvent::Gone);
        Ok(())
    }

    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &PCWSTR) -> Result<()> {
        // One change is reported once per role; the device type's default is this one.
        if flow == eRender && role == eConsole {
            self.0.tell(EndpointEvent::DefaultRender);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// A registered client. Dropping it ends the notifications.
pub(crate) struct Registration {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl Registration {
    pub(crate) fn new(listener: Listener) -> std::result::Result<Self, WasapiError> {
        let (enumerator, client) = (enumerator()?, Client(listener).into());
        // SAFETY: two live interfaces. `Registration` keeps both until it has unregistered.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.map_err(failed(
            "IMMDeviceEnumerator::RegisterEndpointNotificationCallback",
        ))?;
        Ok(Registration { enumerator, client })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: the client was registered with this enumerator, and this is not running
        // inside one of its methods: they only queue events for the thread that owns this.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::testing::recorder;
    use windows::Win32::Media::Audio::{DEVICE_STATE_UNPLUGGED, eCapture, eMultimedia};
    use windows::core::w;

    #[test]
    fn b5_notifications_are_queued_as_endpoint_events() {
        let (listener, events) = recorder();
        let client: IMMNotificationClient = Client(listener).into();
        // SAFETY: a live interface and NUL-terminated string constants.
        unsafe {
            client.OnDeviceAdded(w!("a")).unwrap();
            client
                .OnDeviceStateChanged(w!("a"), DEVICE_STATE_ACTIVE)
                .unwrap();
            client
                .OnDeviceStateChanged(w!("a"), DEVICE_STATE_UNPLUGGED)
                .unwrap();
            client.OnDeviceRemoved(w!("a")).unwrap();
            for (flow, role) in [
                (eRender, eConsole),
                (eRender, eMultimedia),
                (eCapture, eConsole),
            ] {
                client
                    .OnDefaultDeviceChanged(flow, role, PCWSTR::null())
                    .unwrap();
            }
        }
        let a = || DeviceId::new("a");
        let expected = [
            EndpointEvent::Appeared(a()),
            EndpointEvent::Active(a()),
            EndpointEvent::Gone(a()),
            EndpointEvent::Gone(a()),
            EndpointEvent::DefaultRender,
        ];
        assert_eq!(events(), expected);
    }
}
