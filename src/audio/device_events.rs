//! Windows tells us when audio outputs come, go or change the default, so the
//! device list is read again only then instead of every 1.5 seconds.

use std::sync::mpsc::Sender;
use windows::{
    Win32::{
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator,
        },
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
        UI::Shell::PropertiesSystem::PROPERTYKEY,
    },
    core::{PCWSTR, implement},
};

#[implement(IMMNotificationClient)]
struct Client {
    wake: Sender<()>,
}

impl Client {
    fn changed(&self) -> windows::core::Result<()> {
        let _ = self.wake.send(());
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Client {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.changed()
    }

    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.changed()
    }

    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.changed()
    }

    fn OnDefaultDeviceChanged(
        &self,
        _: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        self.changed()
    }

    /// Fires for many property updates; a renamed device is picked up by the
    /// monitor's slow safety-net refresh instead.
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Keeps the registration alive; dropping it unregisters.
pub struct DeviceEvents {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DeviceEvents {
    /// Registers on the calling thread, which this initializes for COM.
    pub fn register(wake: Sender<()>) -> windows::core::Result<Self> {
        // SAFETY: Joins the multithreaded apartment on this worker thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        // SAFETY: Standard creation of the system's device enumerator.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let client: IMMNotificationClient = Client { wake }.into();
        // SAFETY: The client stays alive in `self` until it is unregistered.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Self { enumerator, client })
    }
}

impl Drop for DeviceEvents {
    fn drop(&mut self) {
        // SAFETY: Unregisters the client registered in `register`.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}
