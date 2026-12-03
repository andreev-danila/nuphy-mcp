use std::time::{Duration, Instant};

use hidapi::{DeviceInfo, HidApi, HidDevice};

use crate::error::{Error, Result};
use crate::hid::{HidInterfaceInfo, Transport};
use crate::protocol::{
    AIR75_V3_PID, CONTROL_USAGE, CONTROL_USAGE_PAGE, NUPHY_VID, REPLY_FLAG, REPORT_LEN,
};

/// Default per-command HID read timeout.
const READ_TIMEOUT: Duration = Duration::from_millis(1000);

/// Live USB HID transport backed by `hidapi`.
pub struct HidApiTransport {
    device: Option<HidDevice>,
    serial_number: Option<String>,
    timeout: Duration,
}

impl HidApiTransport {
    /// Open the Air75 V3 raw 64-byte control interface and return all matching NuPhy interfaces.
    pub fn open_air75_v3() -> Result<(Self, Vec<HidInterfaceInfo>, String)> {
        let api = HidApi::new()?;
        let mut interfaces = Vec::new();
        let mut selected_cpath = None;
        let mut selected_path = String::new();
        let mut selected_serial = None;

        for info in api.device_list() {
            if info.vendor_id() != NUPHY_VID {
                continue;
            }
            let path = info.path().to_string_lossy().into_owned();
            let candidate = is_air75_v3_control(info);

            if candidate && selected_cpath.is_none() {
                selected_cpath = Some(info.path().to_owned());
                selected_path.clone_from(&path);
                selected_serial = info.serial_number().map(ToOwned::to_owned);
            }

            interfaces.push(HidInterfaceInfo {
                path,
                vendor_id: info.vendor_id(),
                product_id: info.product_id(),
                interface_number: info.interface_number(),
                usage_page: info.usage_page(),
                usage: info.usage(),
                manufacturer: info.manufacturer_string().map(ToOwned::to_owned),
                product: info.product_string().map(ToOwned::to_owned),
                serial_number: info.serial_number().map(ToOwned::to_owned),
                is_control_candidate: candidate,
            });
        }

        let Some(cpath) = selected_cpath else {
            return Err(Error::DeviceNotFound);
        };

        let device = api.open_path(&cpath)?;
        Ok((
            Self {
                device: Some(device),
                serial_number: selected_serial,
                timeout: READ_TIMEOUT,
            },
            interfaces,
            selected_path,
        ))
    }

    fn active_device(&self) -> Result<&HidDevice> {
        self.device.as_ref().ok_or(Error::DeviceNotFound)
    }

    fn drain_pending_input(device: &HidDevice) -> Result<()> {
        let mut discard = [0u8; REPORT_LEN];
        for _ in 0..8 {
            let n = device.read_timeout(&mut discard, 5)?;
            if n == 0 {
                break;
            }
        }
        Ok(())
    }

    fn write_request(device: &HidDevice, request: &[u8; REPORT_LEN]) -> Result<()> {
        let mut report = [0u8; REPORT_LEN + 1];
        if let Some((report_id, body)) = report.split_first_mut() {
            *report_id = 0x00;
            body.copy_from_slice(request);
        }
        let written = device.write(&report)?;
        if written < REPORT_LEN {
            return Err(Error::Protocol(format!(
                "short HID write: wrote {written} bytes (expected at least {REPORT_LEN})"
            )));
        }
        Ok(())
    }

    fn read_matching_reply(
        device: &HidDevice,
        expected_cmd: u8,
        timeout: Duration,
    ) -> Result<[u8; REPORT_LEN]> {
        let deadline = Instant::now() + timeout;
        let mut raw = [0u8; REPORT_LEN];
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout { cmd: expected_cmd });
            }
            let wait_ms = i32::try_from(remaining.as_millis()).unwrap_or(1000).max(1);
            let read = device.read_timeout(&mut raw, wait_ms)?;
            if read != REPORT_LEN {
                continue;
            }
            let [flag, cmd, ..] = &raw;
            if *flag == REPLY_FLAG && *cmd == expected_cmd {
                return Ok(raw);
            }
        }
    }
}

impl Transport for HidApiTransport {
    fn exchange(
        &mut self,
        request: &[u8; REPORT_LEN],
        expected_cmd: u8,
    ) -> Result<[u8; REPORT_LEN]> {
        let device = self.active_device()?;
        Self::drain_pending_input(device)?;
        Self::write_request(device, request)?;
        Self::read_matching_reply(device, expected_cmd, self.timeout)
    }

    fn reconnect(&mut self) -> Result<()> {
        // Drop the stale handle before re-enumerating macOS IOKit HID interfaces.
        self.device = None;
        let api = HidApi::new()?;
        let mut fallback_path = None;

        for info in api.device_list() {
            if !is_air75_v3_control(info) {
                continue;
            }
            let serial_matches = self
                .serial_number
                .as_deref()
                .is_some_and(|target| info.serial_number() == Some(target));
            if serial_matches {
                let device = api.open_path(info.path())?;
                self.device = Some(device);
                return Ok(());
            }
            if fallback_path.is_none() {
                fallback_path = Some(info.path().to_owned());
            }
        }

        let Some(cpath) = fallback_path else {
            return Err(Error::DeviceNotFound);
        };
        self.device = Some(api.open_path(&cpath)?);
        Ok(())
    }
}

fn is_air75_v3_control(info: &DeviceInfo) -> bool {
    info.vendor_id() == NUPHY_VID
        && info.product_id() == AIR75_V3_PID
        && info.usage_page() == CONTROL_USAGE_PAGE
        && info.usage() == CONTROL_USAGE
}
