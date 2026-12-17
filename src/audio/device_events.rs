//! Windows tells us when audio outputs come, go or change the default, so the
//! device list is read again only then instead of every 1.5 seconds.

use std::sync::mpsc::SyncSender;
use windows::{
    Win32::{
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
        UI::Shell::PropertiesSystem::PROPERTYKEY,
    },
    core::{PCWSTR, implement},
};

#[implement(IMMNotificationClient)]
struct Client {
    wake: SyncSender<()>,
}

impl Client {
    fn changed(&self) -> windows::core::Result<()> {
        let _ = self.wake.try_send(());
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

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: Created only after successful initialization on this worker.
        unsafe { CoUninitialize() };
    }
}

/// Keeps the registration alive; dropping it unregisters.
pub struct DeviceEvents {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    // Drop COM interfaces before leaving the apartment, including on errors.
    _apartment: ComApartment,
}

impl DeviceEvents {
    /// Registers on the calling thread, which this initializes for COM.
    pub fn register(wake: SyncSender<()>) -> windows::core::Result<Self> {
        // SAFETY: Joins the multithreaded apartment on this worker thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        let apartment = ComApartment;
        // SAFETY: Standard creation of the system's device enumerator.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let client: IMMNotificationClient = Client { wake }.into();
        // SAFETY: The client stays alive in `self` until it is unregistered.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }?;
        Ok(Self {
            enumerator,
            client,
            _apartment: apartment,
        })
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
