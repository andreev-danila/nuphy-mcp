use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::protocol::frame::to_hex;

/// NuPhy USB vendor ID (`0x19F5`).
pub const NUPHY_VID: u16 = 0x19F5;
/// NuPhy Air75 V3 USB product ID (`0x1028`).
pub const AIR75_V3_PID: u16 = 0x1028;
/// HID usage page of the Air75 V3 64-byte raw control interface.
pub const CONTROL_USAGE_PAGE: u16 = 0x0001;
/// HID usage ID of the Air75 V3 64-byte raw control interface.
pub const CONTROL_USAGE: u16 = 0x0000;

/// Marker byte indicating extended firmware revision bytes in `GetFirmwareInfo`.
const FIRMWARE_EXTENDED_MARKER: u8 = 0xAA;

/// Keyboard OS profile mode reported by `GetBase` (`0xA0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsMode {
    Mac,
    Windows,
    Unknown(u8),
}

impl From<u8> for OsMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Mac,
            1 => Self::Windows,
            other => Self::Unknown(other),
        }
    }
}

impl OsMode {
    /// Raw profile handle byte used in S4 commands (`0 = Mac, 1 = Windows`).
    pub const fn handle(self) -> u8 {
        match self {
            Self::Mac => 0,
            Self::Windows => 1,
            Self::Unknown(v) => v,
        }
    }

    /// Validated OS mode handle, rejecting `OsMode::Unknown`.
    pub fn known_handle(self) -> Result<u8> {
        match self {
            Self::Mac => Ok(0),
            Self::Windows => Ok(1),
            Self::Unknown(value) => Err(Error::Validation(format!(
                "unsupported OS mode value 0x{value:02x}"
            ))),
        }
    }
}

/// Parsed response from `GetBase` (`0xA0`, `6` active bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BaseInfo {
    pub mode: OsMode,
    pub layer_count: u8,
    pub layers_per_mode: u8,
    pub rows: u8,
    pub cols: u8,
    pub extra_entries: u8,
    pub raw_hex: String,
}

impl BaseInfo {
    /// Parse `GetBase` payload bytes (`6` active bytes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let [
            mode_byte,
            layer_count,
            layers_per_mode,
            rows,
            cols,
            extra_byte,
            ..,
        ] = data
        else {
            return Err(Error::Protocol(format!(
                "GetBase reply too short: {} bytes (need at least 6)",
                data.len()
            )));
        };

        let extra_entries = if extra_byte & 0x80 != 0 {
            extra_byte & 0x7F
        } else {
            2
        };

        Ok(Self {
            mode: OsMode::from(*mode_byte),
            layer_count: *layer_count,
            layers_per_mode: *layers_per_mode,
            rows: *rows,
            cols: *cols,
            extra_entries,
            raw_hex: to_hex(&[
                *mode_byte,
                *layer_count,
                *layers_per_mode,
                *rows,
                *cols,
                *extra_byte,
            ]),
        })
    }

    /// Byte size of a single keymap layer (`2 * (rows * cols + extra_entries)`).
    pub fn layer_byte_len(&self) -> usize {
        let cells = usize::from(self.rows) * usize::from(self.cols);
        2 * (cells + usize::from(self.extra_entries))
    }
}

/// Parsed response from `GetFirmwareInfo` (`0xA1`, `6` active bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FirmwareInfo {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
    pub build: Option<u16>,
    pub version: String,
    pub raw_hex: String,
}

impl FirmwareInfo {
    /// Parse `GetFirmwareInfo` payload bytes (`6` active bytes) using NuPhy IO S4 rules.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let [patch, minor, major, marker, build_lo, build_hi, ..] = data else {
            return Err(Error::Protocol(format!(
                "GetFirmwareInfo reply too short: {} bytes (need at least 6)",
                data.len()
            )));
        };

        let build = (*marker == FIRMWARE_EXTENDED_MARKER)
            .then(|| u16::from_le_bytes([*build_lo, *build_hi]));

        let version = build.map_or_else(
            || format!("{major}.{minor}.{patch}"),
            |rev| format!("{major}.{minor}.{patch}.{rev}"),
        );

        Ok(Self {
            major: *major,
            minor: *minor,
            patch: *patch,
            build,
            version,
            raw_hex: to_hex(&[*patch, *minor, *major, *marker, *build_lo, *build_hi]),
        })
    }

    /// Expected `GetLightState` byte count for S4 Air75 V3 firmware generations.
    pub const fn expected_light_state_len(&self) -> u8 {
        if self.major == 1 && self.minor == 0 && self.patch <= 16 {
            17
        } else {
            22
        }
    }
}

/// Fail-closed hardware capability matrix derived from verified [`FirmwareInfo`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct DeviceCapabilities {
    pub light_state_len: u8,
    pub has_decorative_lighting: bool,
    pub supports_per_key_rgb: bool,
    pub supports_macros: bool,
    pub supports_sleep_config: bool,
    pub supports_accessory_mode: bool,
    pub reserved_palette_indices: &'static [u8],
}

impl DeviceCapabilities {
    /// Resolve verified Air75 V3 capabilities for `fw`, failing closed on unknown versions.
    pub fn for_firmware(fw: &FirmwareInfo) -> Result<Self> {
        match (fw.major, fw.minor, fw.patch, fw.build) {
            (2, 0, 0, Some(7)) => Ok(Self {
                light_state_len: 22,
                has_decorative_lighting: true,
                supports_per_key_rgb: true,
                supports_macros: true,
                supports_sleep_config: true,
                supports_accessory_mode: true,
                reserved_palette_indices: &[],
            }),
            (1, 0, 14, Some(6)) => Ok(Self {
                light_state_len: 17,
                has_decorative_lighting: false,
                supports_per_key_rgb: false,
                supports_macros: true,
                supports_sleep_config: true,
                supports_accessory_mode: true,
                reserved_palette_indices: &[],
            }),
            (1, 0, 16, Some(6)) => Ok(Self {
                light_state_len: 17,
                has_decorative_lighting: false,
                supports_per_key_rgb: true,
                supports_macros: true,
                supports_sleep_config: true,
                supports_accessory_mode: true,
                reserved_palette_indices: &[5, 13],
            }),
            _ => Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "unverified firmware version; failing closed".to_owned(),
            }),
        }
    }

    /// Fail closed if per-key RGB writes (`0xD8`) are unsupported on `fw`.
    pub fn require_per_key_rgb(&self, fw: &FirmwareInfo) -> Result<()> {
        if self.supports_per_key_rgb {
            Ok(())
        } else {
            Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "per-key RGB is unsupported or unverified on this firmware".to_owned(),
            })
        }
    }

    /// Fail closed if macro reads/writes (`0xC2`/`0xC3`) are unsupported on `fw`.
    pub fn require_macros(&self, fw: &FirmwareInfo) -> Result<()> {
        if self.supports_macros {
            Ok(())
        } else {
            Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "macros are unsupported on this firmware".to_owned(),
            })
        }
    }

    /// Fail closed if 22-byte decorative/shape lighting fields are unsupported on `fw`.
    pub fn require_decorative_lighting(&self, fw: &FirmwareInfo) -> Result<()> {
        if self.has_decorative_lighting {
            Ok(())
        } else {
            Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "decorative shape lighting requires 22-byte lighting schema".to_owned(),
            })
        }
    }

    /// Fail closed if sleep configuration (`0xF3`/`0xF5`) is unsupported on `fw`.
    pub fn require_sleep_config(&self, fw: &FirmwareInfo) -> Result<()> {
        if self.supports_sleep_config {
            Ok(())
        } else {
            Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "sleep configuration is unsupported on this firmware".to_owned(),
            })
        }
    }

    /// Fail closed if accessory mode (`0xFB`/`0xFC`) is unsupported on `fw`.
    pub fn require_accessory_mode(&self, fw: &FirmwareInfo) -> Result<()> {
        if self.supports_accessory_mode {
            Ok(())
        } else {
            Err(Error::Firmware {
                firmware: fw.version.clone(),
                reason: "accessory mode configuration is unsupported on this firmware".to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_firmware_info_for_2_0_0_7_and_1_0_14_6() -> Result<()> {
        let fw_2007 = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0, 0x5A, 0x5A])?;
        assert_eq!(fw_2007.version, "2.0.0.7");
        assert_eq!(fw_2007.raw_hex, "00 00 02 aa 07 00");
        assert_eq!(fw_2007.expected_light_state_len(), 22);

        let fw_10146 = FirmwareInfo::parse(&[14, 0, 1, 0xAA, 6, 0, 0, 0])?;
        assert_eq!(fw_10146.version, "1.0.14.6");
        assert_eq!(fw_10146.expected_light_state_len(), 17);

        let fw_10166 = FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0, 0, 0])?;
        assert_eq!(fw_10166.version, "1.0.16.6");
        assert_eq!(fw_10166.expected_light_state_len(), 17);
        Ok(())
    }

    #[test]
    fn parse_base_info_for_mac_and_windows() -> Result<()> {
        let mac = BaseInfo::parse(&[0x00, 0x08, 0x04, 0x06, 0x10, 0x82, 0x5A, 0x5A])?;
        assert_eq!(mac.mode, OsMode::Mac);
        assert_eq!(mac.layer_count, 8);
        assert_eq!(mac.layers_per_mode, 4);
        assert_eq!(mac.rows, 6);
        assert_eq!(mac.cols, 16);
        assert_eq!(mac.extra_entries, 2);
        assert_eq!(mac.layer_byte_len(), 196);
        assert_eq!(mac.raw_hex, "00 08 04 06 10 82");

        let win = BaseInfo::parse(&[0x01, 0x08, 0x04, 0x06, 0x10, 0x82])?;
        assert_eq!(win.mode, OsMode::Windows);
        assert_eq!(win.mode.known_handle()?, 1);
        assert!(OsMode::Unknown(2).known_handle().is_err());
        Ok(())
    }

    #[test]
    fn capabilities_fail_closed_on_unknown_firmware() -> Result<()> {
        let fw_2007 = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let caps_2007 = DeviceCapabilities::for_firmware(&fw_2007)?;
        assert_eq!(caps_2007.light_state_len, 22);
        assert!(caps_2007.has_decorative_lighting);
        assert!(caps_2007.supports_per_key_rgb);
        assert!(caps_2007.supports_macros);
        assert!(caps_2007.supports_sleep_config);
        assert!(caps_2007.supports_accessory_mode);
        assert!(caps_2007.reserved_palette_indices.is_empty());
        caps_2007.require_per_key_rgb(&fw_2007)?;
        caps_2007.require_decorative_lighting(&fw_2007)?;

        let fw_10146 = FirmwareInfo::parse(&[14, 0, 1, 0xAA, 6, 0])?;
        let caps_10146 = DeviceCapabilities::for_firmware(&fw_10146)?;
        assert_eq!(caps_10146.light_state_len, 17);
        assert!(!caps_10146.has_decorative_lighting);
        assert!(!caps_10146.supports_per_key_rgb);
        assert!(matches!(
            caps_10146.require_per_key_rgb(&fw_10146),
            Err(Error::Firmware { .. })
        ));
        assert!(matches!(
            caps_10146.require_decorative_lighting(&fw_10146),
            Err(Error::Firmware { .. })
        ));

        let fw_10166 = FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0])?;
        let caps_10166 = DeviceCapabilities::for_firmware(&fw_10166)?;
        assert_eq!(caps_10166.light_state_len, 17);
        assert!(!caps_10166.has_decorative_lighting);
        assert!(caps_10166.supports_per_key_rgb);
        assert!(caps_10166.supports_macros);
        assert!(caps_10166.supports_sleep_config);
        assert!(caps_10166.supports_accessory_mode);
        assert_eq!(caps_10166.reserved_palette_indices, &[5, 13]);
        caps_10166.require_per_key_rgb(&fw_10166)?;
        caps_10166.require_macros(&fw_10166)?;
        caps_10166.require_sleep_config(&fw_10166)?;
        caps_10166.require_accessory_mode(&fw_10166)?;
        assert!(matches!(
            caps_10166.require_decorative_lighting(&fw_10166),
            Err(Error::Firmware { .. })
        ));

        let fw_unknown = FirmwareInfo::parse(&[8, 0, 2, 0xAA, 0, 0])?;
        assert!(matches!(
            DeviceCapabilities::for_firmware(&fw_unknown),
            Err(Error::Firmware { .. })
        ));

        let fw_future = FirmwareInfo::parse(&[9, 9, 9, 0xAA, 9, 0])?;
        assert!(matches!(
            DeviceCapabilities::for_firmware(&fw_future),
            Err(Error::Firmware { .. })
        ));
        Ok(())
    }
}
