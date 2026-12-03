//! Sleep timer and accessory mode protocol codecs (`0xF3`/`0xF5`, `0xFA`..`0xFC`).

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::protocol::AccessoryMode;

/// Minimum supported sleep timer duration in minutes (`0xF3` / `0xF5`).
pub const SLEEP_MIN_MINUTES: u8 = 5;
/// Maximum supported sleep timer duration in minutes (`0xF3` / `0xF5`).
pub const SLEEP_MAX_MINUTES: u8 = 127;
/// Byte offset inside the S4 `AppDefine` table (`0xFB` / `0xFC`) storing accessory mode.
pub const ACCESSORY_APP_DEFINE_ADDR: u16 = 168;

/// Decoded 4-byte sleep timer configuration (`0xF3` `GetSleepInfo` / `0xF5` `SetSleepCfg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepConfig {
    pub auto_sleep_enabled: bool,
    pub level1_minutes: u8,
    pub level2_minutes: u8,
    pub reserved: u8,
}

/// Parse 4 active bytes from `GetSleepInfo` (`0xF3`) into [`SleepConfig`].
///
/// Allows reading whatever timer bytes are currently stored in hardware while
/// preserving `reserved` (`byte[3]`, e.g. `0x04` on FW `2.0.0.7`).
pub fn parse_sleep_info(data: &[u8]) -> Result<SleepConfig> {
    let [enabled, level1_minutes, level2_minutes, reserved, ..] = data else {
        return Err(Error::Protocol(format!(
            "GetSleepInfo reply too short: {} bytes (need at least 4)",
            data.len()
        )));
    };

    Ok(SleepConfig {
        auto_sleep_enabled: *enabled != 0,
        level1_minutes: *level1_minutes,
        level2_minutes: *level2_minutes,
        reserved: *reserved,
    })
}

/// Validate a sleep timer duration in minutes (`5..=127`, independent between levels).
pub fn validate_sleep_minutes(minutes: u8) -> Result<u8> {
    if !(SLEEP_MIN_MINUTES..=SLEEP_MAX_MINUTES).contains(&minutes) {
        return Err(Error::Validation(format!(
            "sleep timer {minutes} minutes must be within {SLEEP_MIN_MINUTES}..={SLEEP_MAX_MINUTES}"
        )));
    }
    Ok(minutes)
}

/// Validate and encode [`SleepConfig`] into the 4-byte `SetSleepCfg` (`0xF5`) payload.
///
/// Preserves `cfg.reserved` verbatim (for example `0x04` on Air75 V3 FW `2.0.0.7`).
pub fn encode_sleep_cfg(cfg: &SleepConfig) -> Result<[u8; 4]> {
    let level1 = validate_sleep_minutes(cfg.level1_minutes)?;
    let level2 = validate_sleep_minutes(cfg.level2_minutes)?;
    Ok([
        u8::from(cfg.auto_sleep_enabled),
        level1,
        level2,
        cfg.reserved,
    ])
}

/// Parse the big-endian `u16` `AppDefine` table size from `GetAppDefineSize` (`0xFA`).
pub fn parse_app_define_size(data: &[u8]) -> Result<u16> {
    let [hi, lo, ..] = data else {
        return Err(Error::Protocol(format!(
            "GetAppDefineSize reply too short: {} bytes (need at least 2)",
            data.len()
        )));
    };
    Ok(u16::from_be_bytes([*hi, *lo]))
}

/// Fail closed if `addr >= size` before reading or writing `AppDefine` (`0xFB` / `0xFC`).
pub fn validate_app_define_bounds(addr: u16, size: u16) -> Result<()> {
    if addr >= size {
        return Err(Error::Protocol(format!(
            "AppDefine address {addr} is out of bounds for table size {size}"
        )));
    }
    Ok(())
}

/// Encode [`AccessoryMode`] into the 1-byte `SetAppDefine` (`0xFC@168`) payload.
pub fn encode_accessory_mode(mode: AccessoryMode) -> Result<[u8; 1]> {
    match mode {
        AccessoryMode::Knob => Ok([0x00]),
        AccessoryMode::Button => Ok([0x01]),
        AccessoryMode::Unknown(raw) => Err(Error::Validation(format!(
            "unsupported accessory mode value 0x{raw:02x} (expected knob or button)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_encode_sleep_config_preserves_reserved_byte() -> Result<()> {
        let raw = [0x01, 0x06, 0x18, 0x04];
        let parsed = parse_sleep_info(&raw)?;
        assert_eq!(
            parsed,
            SleepConfig {
                auto_sleep_enabled: true,
                level1_minutes: 6,
                level2_minutes: 24,
                reserved: 0x04,
            }
        );

        let encoded = encode_sleep_cfg(&parsed)?;
        assert_eq!(encoded, raw);

        // Current hardware bytes outside 5..=127 still parse on read.
        let unvalidated_read = parse_sleep_info(&[0x00, 0x01, 0xFF, 0x09])?;
        assert!(!unvalidated_read.auto_sleep_enabled);
        assert_eq!(unvalidated_read.level1_minutes, 1);
        assert_eq!(unvalidated_read.level2_minutes, 255);
        assert_eq!(unvalidated_read.reserved, 0x09);

        assert!(parse_sleep_info(&[0x01, 0x06, 0x18]).is_err());
        Ok(())
    }

    #[test]
    fn sleep_minutes_bounds_are_independent_within_5_to_127() -> Result<()> {
        assert_eq!(validate_sleep_minutes(SLEEP_MIN_MINUTES)?, 5);
        assert_eq!(validate_sleep_minutes(SLEEP_MAX_MINUTES)?, 127);

        assert!(matches!(
            validate_sleep_minutes(4),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            validate_sleep_minutes(128),
            Err(Error::Validation(_))
        ));

        // level1 > level2 is explicitly permitted by Air75 V3 protocol/UI.
        let cfg = SleepConfig {
            auto_sleep_enabled: false,
            level1_minutes: 60,
            level2_minutes: 10,
            reserved: 0x04,
        };
        assert_eq!(encode_sleep_cfg(&cfg)?, [0x00, 60, 10, 0x04]);

        let bad_l1 = SleepConfig {
            level1_minutes: 0,
            ..cfg
        };
        assert!(matches!(
            encode_sleep_cfg(&bad_l1),
            Err(Error::Validation(_))
        ));

        let bad_l2 = SleepConfig {
            level2_minutes: 200,
            ..cfg
        };
        assert!(matches!(
            encode_sleep_cfg(&bad_l2),
            Err(Error::Validation(_))
        ));
        Ok(())
    }

    #[test]
    fn app_define_size_bounds_and_accessory_mode_codec() -> Result<()> {
        // Live FW 2.0.0.7 trace: 03 b0 = 944 bytes, plus trailing padding bytes.
        let size = parse_app_define_size(&[0x03, 0xB0, 0x00, 0x00])?;
        assert_eq!(size, 944);
        validate_app_define_bounds(ACCESSORY_APP_DEFINE_ADDR, size)?;

        assert!(parse_app_define_size(&[0x03]).is_err());
        assert!(matches!(
            validate_app_define_bounds(168, 168),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            validate_app_define_bounds(168, 0),
            Err(Error::Protocol(_))
        ));

        assert_eq!(encode_accessory_mode(AccessoryMode::Knob)?, [0x00]);
        assert_eq!(encode_accessory_mode(AccessoryMode::Button)?, [0x01]);
        assert!(matches!(
            encode_accessory_mode(AccessoryMode::Unknown(2)),
            Err(Error::Validation(_))
        ));
        Ok(())
    }
}
