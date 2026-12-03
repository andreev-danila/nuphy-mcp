pub mod hidapi_transport;
pub mod mock;
pub mod session;

pub use hidapi_transport::HidApiTransport;
pub use mock::{MockFault, MockTransport};
pub use session::{DeviceSessionInfo, HidSession};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::protocol::{
    AccessoryMode, BaseInfo, Command, DeviceCapabilities, FirmwareInfo, LightStateSnapshot,
    REPORT_LEN, SleepInfo,
};

/// App-define byte offset for the swappable knob/button accessory setting.
const ACCESSORY_ADDR: u16 = 168;

/// Metadata for a discovered USB HID interface.
#[derive(Debug, Clone, Serialize)]
pub struct HidInterfaceInfo {
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub interface_number: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    pub is_control_candidate: bool,
}

/// Complete read-only diagnostic snapshot from a connected Air75 V3.
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub interfaces: Vec<HidInterfaceInfo>,
    pub selected_path: String,
    pub session_key_negotiated: bool,
    pub firmware: std::result::Result<FirmwareInfo, String>,
    pub capabilities: std::result::Result<DeviceCapabilities, String>,
    pub base: std::result::Result<BaseInfo, String>,
    pub sleep: std::result::Result<SleepInfo, String>,
    pub accessory: std::result::Result<AccessoryMode, String>,
    pub lighting: std::result::Result<LightStateSnapshot, String>,
}

/// Abstraction over a 64-byte raw HID report channel for live and mock transports.
pub trait Transport: Send {
    /// Send a 64-byte request frame and wait for the matching 64-byte reply frame.
    fn exchange(
        &mut self,
        request: &[u8; REPORT_LEN],
        expected_cmd: u8,
    ) -> Result<[u8; REPORT_LEN]>;

    /// Re-open the underlying HID channel after a disconnect or timeout.
    fn reconnect(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Run a strictly read-only live probe against the connected NuPhy Air75 V3.
pub fn probe_connected_air75_v3() -> Result<ProbeReport> {
    let (transport, interfaces, selected_path) = HidApiTransport::open_air75_v3()?;
    let session = HidSession::from_transport(transport);
    Ok(run_probe_with_session(&session, interfaces, selected_path))
}

/// Run a strictly read-only diagnostic probe through an initialized or lazy [`HidSession`].
pub fn run_probe_with_session(
    session: &HidSession,
    interfaces: Vec<HidInterfaceInfo>,
    selected_path: String,
) -> ProbeReport {
    let firmware_parsed = session
        .read_frame(Command::GetFirmwareInfo, 8, 0, 0)
        .and_then(|reply| FirmwareInfo::parse(&reply.data));

    let capabilities = firmware_parsed
        .as_ref()
        .map_err(ToString::to_string)
        .and_then(|fw| DeviceCapabilities::for_firmware(fw).map_err(|err| err.to_string()));

    let firmware = firmware_parsed
        .as_ref()
        .map_err(ToString::to_string)
        .cloned();

    let base_parsed = session
        .read_frame(Command::GetBase, 8, 0, 0)
        .and_then(|reply| BaseInfo::parse(&reply.data));
    let base = base_parsed.as_ref().map_err(ToString::to_string).cloned();

    let sleep = session
        .read_frame(Command::GetSleepInfo, 4, 0, 0)
        .and_then(|reply| SleepInfo::parse(&reply.data))
        .map_err(|err| err.to_string());

    let accessory = session
        .read_frame(Command::GetAppDefine, 1, ACCESSORY_ADDR, 0)
        .and_then(|reply| {
            reply
                .data
                .first()
                .copied()
                .map(AccessoryMode::from)
                .ok_or_else(|| Error::Protocol("GetAppDefine returned empty payload".to_owned()))
        })
        .map_err(|err| err.to_string());

    let light_len = capabilities.as_ref().map_or_else(
        |_| {
            firmware_parsed
                .as_ref()
                .map_or(22, FirmwareInfo::expected_light_state_len)
        },
        |caps| caps.light_state_len,
    );
    let profile_handle = base_parsed.as_ref().map_or(0, |info| info.mode.handle());

    let lighting = session
        .read_frame(Command::GetLightState, light_len, 0, profile_handle)
        .and_then(|reply| LightStateSnapshot::parse(profile_handle, &reply.data))
        .map_err(|err| err.to_string());

    let session_key_negotiated = session.session_key().is_ok_and(|opt| opt.is_some());

    ProbeReport {
        interfaces,
        selected_path,
        session_key_negotiated,
        firmware,
        capabilities,
        base,
        sleep,
        accessory,
        lighting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::OsMode;

    #[test]
    fn probe_with_session_decodes_fw_2_0_0_7_with_preexisting_0x11_key() -> Result<()> {
        let session =
            HidSession::from_transport(MockTransport::fw_2_0_0_7().with_initial_session_key(0x11));
        let report = run_probe_with_session(&session, Vec::new(), "mock://air75-v3".to_owned());

        assert!(report.session_key_negotiated);
        let fw = report.firmware.map_err(Error::Protocol)?;
        assert_eq!(fw.version, "2.0.0.7");

        let caps = report.capabilities.map_err(Error::Protocol)?;
        assert_eq!(caps.light_state_len, 22);
        assert!(caps.has_decorative_lighting);
        assert!(caps.supports_per_key_rgb);

        let base = report.base.map_err(Error::Protocol)?;
        assert_eq!(base.mode, OsMode::Mac);
        assert_eq!(base.layer_count, 8);
        assert_eq!(base.layers_per_mode, 4);
        assert_eq!(base.rows, 6);
        assert_eq!(base.cols, 16);

        let accessory = report.accessory.map_err(Error::Protocol)?;
        assert_eq!(accessory, AccessoryMode::Knob);

        let lighting = report.lighting.map_err(Error::Protocol)?;
        assert_eq!(lighting.byte_len, 22);
        assert_eq!(lighting.main_rgb, [0x40, 0x00, 0x35]);
        assert_eq!(lighting.shape_color, Some([0xff, 0x00, 0x00]));
        Ok(())
    }

    #[test]
    fn probe_with_session_flags_unknown_firmware_capabilities_fail_closed() -> Result<()> {
        let session = HidSession::from_transport(MockTransport::with_raw_firmware([
            9, 9, 9, 0xAA, 1, 0, 0, 0,
        ]));
        let report = run_probe_with_session(&session, Vec::new(), "mock://unknown".to_owned());

        let fw = report.firmware.map_err(Error::Protocol)?;
        assert_eq!(fw.version, "9.9.9.1");
        assert!(report.capabilities.is_err());
        Ok(())
    }
}
