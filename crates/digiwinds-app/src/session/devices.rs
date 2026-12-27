//! Changing devices, through the session. The session holds what is in use and what was asked for;
//! the host does the slow work and reports back.

use super::{Outcome, Session};
use crate::devices::DeviceSettings;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceState {
    /// What the engine runs with.
    pub active: DeviceSettings,
    /// Asked for and not yet running.
    pub pending: Option<DeviceSettings>,
    /// Counts finished requests, so a client can tell that a new result is in.
    pub finished: u64,
    /// What the last finished request reported: why it failed, or what works only in part.
    pub result: Result<Option<String>, String>,
}

impl Default for Changes {
    fn default() -> Self {
        let state = DeviceState { active: DeviceSettings::default(), pending: None, finished: 0, result: Ok(None) };
        Self { state, queued: None, running: None }
    }
}

pub(super) struct Changes {
    state: DeviceState,
    /// Not yet given to the host.
    queued: Option<DeviceSettings>,
    /// With the host.
    running: Option<DeviceSettings>,
}

impl Session {
    /// What the host started with.
    pub fn set_devices(&mut self, devices: DeviceSettings) {
        self.devices.state.active = devices;
    }

    pub fn devices(&self) -> DeviceState {
        let mut state = self.devices.state.clone();
        state.pending = self.devices.queued.clone().or_else(|| self.devices.running.clone());
        state
    }

    /// Silences the instrument and asks the host to change devices. A newer request replaces one
    /// the host has not started on.
    pub fn request_devices(&mut self, devices: DeviceSettings) {
        self.panic();
        self.devices.queued = Some(devices);
    }

    /// The host is done with [`Outcome::ApplyDevices`]: with a note on what works only in part, or
    /// with why the previous devices are still in use.
    pub fn devices_applied(&mut self, result: Result<Option<String>, String>) -> Vec<Outcome> {
        let Some(devices) = self.devices.running.take() else { return Vec::new() };
        let state = &mut self.devices.state;
        state.finished += 1;
        state.result = result;
        match &state.result {
            Ok(_) => {
                state.active = devices.clone();
                vec![Outcome::PersistDevices(devices)]
            }
            Err(e) => vec![Outcome::Notice(format!("devices: {e}"))],
        }
    }

    pub(super) fn next_device_request(&mut self) -> Option<Outcome> {
        if self.devices.running.is_some() {
            return None;
        }
        self.devices.running = self.devices.queued.take();
        self.devices.running.clone().map(Outcome::ApplyDevices)
    }
}
