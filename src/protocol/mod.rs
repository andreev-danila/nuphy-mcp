pub mod device;
pub mod frame;
pub mod keymap;
pub mod lighting;
pub mod macros;
pub mod settings;

pub use device::{
    AIR75_V3_PID, BaseInfo, CONTROL_USAGE, CONTROL_USAGE_PAGE, DeviceCapabilities, FirmwareInfo,
    NUPHY_VID, OsMode,
};
pub use frame::{
    Command, HEADER_LEN, MAX_PAYLOAD_LEN, PER_KEY_RGB_CHUNK_LEN, REPLY_FLAG, REPORT_LEN,
    REQUEST_FLAG, ReadChunk, ReplyFrame, SECRET_KEY_FALLBACK, SECRET_KEY_INDEX,
    build_secret_key_request, checksum, decode_reply, derive_session_key, encode_request,
    generate_secret_key_payload, plan_read_chunks, plan_write_chunks, to_hex,
    verify_secret_key_reply,
};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Parsed response from `GetSleepInfo` (`0xF3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepInfo {
    pub auto_sleep_enabled: bool,
    pub level1_minutes: u8,
    pub level2_minutes: u8,
    pub reserved: u8,
    pub raw_hex: String,
}

impl SleepInfo {
    /// Parse `GetSleepInfo` payload bytes (`4` active bytes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let [enabled, level1_minutes, level2_minutes, reserved, ..] = data else {
            return Err(Error::Protocol(format!(
                "GetSleepInfo reply too short: {} bytes (need at least 4)",
                data.len()
            )));
        };

        Ok(Self {
            auto_sleep_enabled: *enabled != 0,
            level1_minutes: *level1_minutes,
            level2_minutes: *level2_minutes,
            reserved: *reserved,
            raw_hex: to_hex(&[*enabled, *level1_minutes, *level2_minutes, *reserved]),
        })
    }
}

/// Swappable top-right accessory mode reported by `GetAppDefine` (`0xFB`, addr `168`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessoryMode {
    Knob,
    Button,
    Unknown(u8),
}

impl From<u8> for AccessoryMode {
    fn from(value: u8) -> Self {
        match value {
            0 => Self::Knob,
            1 => Self::Button,
            other => Self::Unknown(other),
        }
    }
}

/// Snapshot of `GetLightState` (`0xD5`) with decoded main, side, and 22-byte shape fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightStateSnapshot {
    pub profile_handle: u8,
    pub byte_len: usize,
    pub main_effect: u8,
    pub main_brightness: u8,
    pub main_speed: u8,
    pub main_direction: u8,
    pub main_mode_flag: u8,
    pub main_palette: u8,
    pub main_rgb: [u8; 3],
    pub side_effect: u8,
    pub side_brightness: u8,
    pub side_speed: u8,
    pub side_mode_flag: u8,
    pub side_palette: u8,
    pub side_rgb: [u8; 3],
    pub shape: Option<u8>,
    pub shape_color: Option<[u8; 3]>,
    pub shape_speed: Option<u8>,
    pub raw_hex: String,
}

impl LightStateSnapshot {
    /// Parse `GetLightState` payload bytes (`17`-byte or `22`-byte S4 schema).
    pub fn parse(profile_handle: u8, data: &[u8]) -> Result<Self> {
        let [
            main_effect,
            main_brightness,
            main_speed,
            main_direction,
            main_mode_flag,
            main_palette,
            main_r,
            main_g,
            main_b,
            side_effect,
            side_brightness,
            side_speed,
            side_mode_flag,
            side_palette,
            side_r,
            side_g,
            side_b,
            tail @ ..,
        ] = data
        else {
            return Err(Error::Protocol(format!(
                "GetLightState reply too short: {} bytes (need at least 17)",
                data.len()
            )));
        };

        let (shape, shape_color, shape_speed, active_len) = match tail {
            [shape_b, shape_r, shape_g, shape_bl, shape_spd, ..] => (
                Some(*shape_b & 0x07),
                Some([*shape_r, *shape_g, *shape_bl]),
                Some(*shape_spd),
                22,
            ),
            _ => (None, None, None, 17),
        };

        let active_slice = data.get(..active_len).unwrap_or(data);

        Ok(Self {
            profile_handle,
            byte_len: active_slice.len(),
            main_effect: *main_effect,
            main_brightness: *main_brightness,
            main_speed: *main_speed,
            main_direction: *main_direction,
            main_mode_flag: *main_mode_flag,
            main_palette: *main_palette,
            main_rgb: [*main_r, *main_g, *main_b],
            side_effect: *side_effect,
            side_brightness: *side_brightness,
            side_speed: *side_speed,
            side_mode_flag: *side_mode_flag,
            side_palette: *side_palette,
            side_rgb: [*side_r, *side_g, *side_b],
            shape,
            shape_color,
            shape_speed,
            raw_hex: to_hex(active_slice),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_light_state_22_and_17_byte_schemas() -> Result<()> {
        let mac_22 = [
            0x11, 0x19, 0x03, 0x00, 0x00, 0x00, 0x40, 0x00, 0x35, 0x00, 0x28, 0x02, 0x00, 0x00,
            0x6f, 0x00, 0x33, 0x00, 0xff, 0x00, 0x00, 0x02,
        ];
        let parsed_22 = LightStateSnapshot::parse(0, &mac_22)?;
        assert_eq!(parsed_22.byte_len, 22);
        assert_eq!(parsed_22.main_rgb, [0x40, 0x00, 0x35]);
        assert_eq!(parsed_22.side_rgb, [0x6f, 0x00, 0x33]);
        assert_eq!(parsed_22.shape, Some(0));
        assert_eq!(parsed_22.shape_color, Some([0xff, 0x00, 0x00]));
        assert_eq!(parsed_22.shape_speed, Some(2));

        let legacy_17 = mac_22.get(..17).unwrap_or(&[]);
        let parsed_17 = LightStateSnapshot::parse(1, legacy_17)?;
        assert_eq!(parsed_17.byte_len, 17);
        assert_eq!(parsed_17.shape, None);
        assert_eq!(parsed_17.shape_color, None);
        assert_eq!(parsed_17.shape_speed, None);
        Ok(())
    }
}
