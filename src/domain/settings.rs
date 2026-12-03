//! Safe read-modify-write sleep timer and accessory mode domain services.

use serde::{Deserialize, Serialize};

use crate::domain::{
    BackupCategory, BackupRecord, BackupStore, FieldDiff, MutationResult, PreparedRmw,
    RmwOperation, execute_rmw, verify_read_back_bytes,
};
use crate::error::{Error, Result};
use crate::hid::{DeviceSessionInfo, HidSession};
use crate::protocol::settings::{
    ACCESSORY_APP_DEFINE_ADDR, SleepConfig, encode_accessory_mode, encode_sleep_cfg,
    parse_app_define_size, parse_sleep_info, validate_app_define_bounds, validate_sleep_minutes,
};
use crate::protocol::{AccessoryMode, Command};

/// Complete sleep timer and accessory mode snapshot read from the keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSnapshot {
    pub sleep: SleepConfig,
    pub accessory: AccessoryMode,
    pub app_define_size: u16,
}

/// Partial update request for sleep timers and/or top-right accessory mode.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsPatch {
    pub auto_sleep: Option<bool>,
    pub level1_minutes: Option<u8>,
    pub level2_minutes: Option<u8>,
    #[serde(default)]
    pub accessory: Option<AccessoryMode>,
}

/// Read current sleep configuration (`0xF3`), `AppDefine` table size (`0xFA`), and
/// accessory mode (`0xFB@168`) from the keyboard.
pub fn get_settings(session: &HidSession) -> Result<SettingsSnapshot> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        get_settings_in_lock(session, &info)
    })
}

pub(crate) fn get_settings_in_lock(
    session: &HidSession,
    info: &DeviceSessionInfo,
) -> Result<SettingsSnapshot> {
    info.capabilities.require_sleep_config(&info.firmware)?;
    info.capabilities.require_accessory_mode(&info.firmware)?;

    let (_, sleep) = read_sleep_raw(session)?;
    let (app_define_size, _, accessory) = read_accessory_raw(session)?;

    Ok(SettingsSnapshot {
        sleep,
        accessory,
        app_define_size,
    })
}

/// Safely read-modify-write sleep timers (`0xF5`) and/or accessory mode (`0xFC@168`)
/// via the shared 8-step RMW pipeline.
pub fn update_settings(
    session: &HidSession,
    store: &BackupStore,
    patch: &SettingsPatch,
    dry_run: bool,
) -> Result<MutationResult> {
    let op = UpdateSettingsOp {
        patch: patch.clone(),
    };
    execute_rmw(session, store, dry_run, &op)
}

/// Restore a [`BackupCategory::Settings`] record (`5`-byte sleep+accessory or `4`-byte sleep-only)
/// with diff computation, `dry_run` support, and read-back verification.
///
/// Callers invoking this from `domain::restore_backup` already hold `HidSession::with_rmw_lock`.
pub fn restore_settings_from_backup(
    session: &HidSession,
    backup: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    let parsed = parse_settings_backup(backup)?;
    let info = session.refresh_device_info()?;
    validate_restore_guards(&info, backup, parsed.accessory.is_some())?;

    let (current_sleep_raw, current_sleep) = read_sleep_raw(session)?;
    let current_acc = if parsed.accessory.is_some() {
        let (_, acc_byte, acc_mode) = read_accessory_raw(session)?;
        Some((acc_byte, acc_mode))
    } else {
        None
    };

    let mut diff = Vec::new();
    push_sleep_diffs(&mut diff, current_sleep, parsed.sleep);
    let accessory_changed = match (current_acc, parsed.accessory) {
        (Some((cur_byte, cur_mode)), Some((tgt_byte, tgt_mode))) => {
            if cur_mode != tgt_mode {
                diff.push(FieldDiff::new(
                    "accessory",
                    format_accessory_mode(cur_mode),
                    format_accessory_mode(tgt_mode),
                ));
            }
            cur_byte != tgt_byte
        }
        _ => false,
    };

    let sleep_changed = current_sleep_raw != parsed.sleep_bytes;
    if diff.is_empty() && !sleep_changed && !accessory_changed {
        return Ok(MutationResult::unchanged());
    }
    if dry_run {
        return Ok(MutationResult::dry_run(diff));
    }

    apply_and_verify_settings(
        session,
        sleep_changed,
        parsed.sleep_bytes,
        parsed.accessory.map(|(byte, _)| (accessory_changed, byte)),
    )?;

    Ok(MutationResult::applied(
        Some(backup.metadata.backup_id.clone()),
        diff,
        true,
    ))
}

struct SettingsState {
    sleep_raw: [u8; 4],
    sleep: SleepConfig,
    accessory_byte: u8,
    accessory: AccessoryMode,
    app_define_size: u16,
}

struct SettingsTarget {
    sleep_changed: bool,
    expected_sleep_bytes: [u8; 4],
    accessory_changed: bool,
    expected_accessory_byte: u8,
}

struct UpdateSettingsOp {
    patch: SettingsPatch,
}

impl RmwOperation for UpdateSettingsOp {
    type State = SettingsState;
    type Target = SettingsTarget;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        info.capabilities.require_sleep_config(&info.firmware)?;
        info.capabilities.require_accessory_mode(&info.firmware)
    }

    fn read_current(&self, session: &HidSession, _info: &DeviceSessionInfo) -> Result<Self::State> {
        let (sleep_raw, sleep) = read_sleep_raw(session)?;
        let (app_define_size, accessory_byte, accessory) = read_accessory_raw(session)?;
        Ok(SettingsState {
            sleep_raw,
            sleep,
            accessory_byte,
            accessory,
            app_define_size,
        })
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        if let Some(level1) = self.patch.level1_minutes {
            let _ = validate_sleep_minutes(level1)?;
        }
        if let Some(level2) = self.patch.level2_minutes {
            let _ = validate_sleep_minutes(level2)?;
        }
        if let Some(mode) = self.patch.accessory {
            let _ = encode_accessory_mode(mode)?;
        }

        let next_sleep = SleepConfig {
            auto_sleep_enabled: self
                .patch
                .auto_sleep
                .unwrap_or(current.sleep.auto_sleep_enabled),
            level1_minutes: self
                .patch
                .level1_minutes
                .unwrap_or(current.sleep.level1_minutes),
            level2_minutes: self
                .patch
                .level2_minutes
                .unwrap_or(current.sleep.level2_minutes),
            reserved: current.sleep.reserved,
        };
        let next_accessory = self.patch.accessory.unwrap_or(current.accessory);

        let sleep_changed = next_sleep != current.sleep;
        let expected_sleep_bytes = if sleep_changed {
            encode_sleep_cfg(&next_sleep)?
        } else {
            current.sleep_raw
        };

        let accessory_changed = next_accessory != current.accessory;
        let expected_accessory_byte = if accessory_changed {
            let [encoded] = encode_accessory_mode(next_accessory)?;
            encoded
        } else {
            current.accessory_byte
        };

        let mut diff = Vec::new();
        push_sleep_diffs(&mut diff, current.sleep, next_sleep);
        if accessory_changed {
            diff.push(FieldDiff::new(
                "accessory",
                format_accessory_mode(current.accessory),
                format_accessory_mode(next_accessory),
            ));
        }

        let [s0, s1, s2, s3] = current.sleep_raw;
        let backup_raw_bytes = vec![s0, s1, s2, s3, current.accessory_byte];
        let backup_snapshot = serde_json::to_value(SettingsSnapshot {
            sleep: current.sleep,
            accessory: current.accessory,
            app_define_size: current.app_define_size,
        })
        .map_err(|err| Error::Backup(format!("serialize settings backup snapshot: {err}")))?;

        Ok(PreparedRmw {
            diff,
            backup_category: BackupCategory::Settings,
            backup_os_mode: info.base.mode,
            backup_raw_bytes,
            backup_snapshot,
            backup_note: Some("pre-update settings".to_owned()),
            target: SettingsTarget {
                sleep_changed,
                expected_sleep_bytes,
                accessory_changed,
                expected_accessory_byte,
            },
        })
    }

    fn write(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        if target.sleep_changed {
            let _ =
                session.write_frame(Command::SetSleepCfg, 0, 0, &target.expected_sleep_bytes)?;
        }
        if target.accessory_changed {
            let _ = session.write_frame(
                Command::SetAppDefine,
                ACCESSORY_APP_DEFINE_ADDR,
                0,
                &[target.expected_accessory_byte],
            )?;
        }
        Ok(())
    }

    fn verify(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let (actual_sleep, _) = read_sleep_raw(session)?;
        verify_read_back_bytes("sleep", &target.expected_sleep_bytes, &actual_sleep)?;

        let acc_reply =
            session.read_frame(Command::GetAppDefine, 1, ACCESSORY_APP_DEFINE_ADDR, 0)?;
        verify_read_back_bytes(
            "accessory",
            &[target.expected_accessory_byte],
            &acc_reply.data,
        )?;
        Ok(())
    }
}

struct ParsedSettingsBackup {
    sleep: SleepConfig,
    sleep_bytes: [u8; 4],
    accessory: Option<(u8, AccessoryMode)>,
}

fn parse_settings_backup(backup: &BackupRecord) -> Result<ParsedSettingsBackup> {
    if backup.metadata.category != BackupCategory::Settings {
        return Err(Error::Backup(format!(
            "backup {} has category {:?} (expected {:?})",
            backup.metadata.backup_id,
            backup.metadata.category,
            BackupCategory::Settings
        )));
    }

    match backup.raw_bytes.as_slice() {
        [s0, s1, s2, s3] => {
            let sleep = parse_sleep_info(&[*s0, *s1, *s2, *s3])?;
            let sleep_bytes = encode_sleep_cfg(&sleep)?;
            Ok(ParsedSettingsBackup {
                sleep,
                sleep_bytes,
                accessory: None,
            })
        }
        [s0, s1, s2, s3, acc_byte] => {
            let sleep = parse_sleep_info(&[*s0, *s1, *s2, *s3])?;
            let sleep_bytes = encode_sleep_cfg(&sleep)?;
            let mode = AccessoryMode::from(*acc_byte);
            let [encoded_acc] = encode_accessory_mode(mode)?;
            Ok(ParsedSettingsBackup {
                sleep,
                sleep_bytes,
                accessory: Some((encoded_acc, mode)),
            })
        }
        other => Err(Error::Backup(format!(
            "settings backup {} has invalid payload length {} (expected 4 or 5 bytes)",
            backup.metadata.backup_id,
            other.len()
        ))),
    }
}

fn validate_restore_guards(
    info: &DeviceSessionInfo,
    backup: &BackupRecord,
    includes_accessory: bool,
) -> Result<()> {
    info.capabilities.require_sleep_config(&info.firmware)?;
    if includes_accessory {
        info.capabilities.require_accessory_mode(&info.firmware)?;
    }
    if backup.metadata.firmware_version != info.firmware.version {
        return Err(Error::Firmware {
            firmware: info.firmware.version.clone(),
            reason: format!(
                "backup {} targets firmware {}, refusing cross-firmware restore",
                backup.metadata.backup_id, backup.metadata.firmware_version
            ),
        });
    }
    if backup.metadata.os_mode != info.base.mode {
        return Err(Error::Backup(format!(
            "backup {} targets OS mode {:?}, current device mode is {:?}",
            backup.metadata.backup_id, backup.metadata.os_mode, info.base.mode
        )));
    }
    Ok(())
}

fn apply_and_verify_settings(
    session: &HidSession,
    sleep_changed: bool,
    sleep_bytes: [u8; 4],
    accessory: Option<(bool, u8)>,
) -> Result<()> {
    if sleep_changed {
        let _ = session.write_frame(Command::SetSleepCfg, 0, 0, &sleep_bytes)?;
    }
    if let Some((true, acc_byte)) = accessory {
        let _ = session.write_frame(
            Command::SetAppDefine,
            ACCESSORY_APP_DEFINE_ADDR,
            0,
            &[acc_byte],
        )?;
    }

    let (actual_sleep, _) = read_sleep_raw(session)?;
    verify_read_back_bytes("sleep", &sleep_bytes, &actual_sleep)?;

    if let Some((_, expected_acc_byte)) = accessory {
        let acc_reply =
            session.read_frame(Command::GetAppDefine, 1, ACCESSORY_APP_DEFINE_ADDR, 0)?;
        verify_read_back_bytes("accessory", &[expected_acc_byte], &acc_reply.data)?;
    }
    Ok(())
}

fn read_sleep_raw(session: &HidSession) -> Result<([u8; 4], SleepConfig)> {
    let reply = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
    let [b0, b1, b2, b3, ..] = reply.data.as_slice() else {
        return Err(Error::Protocol(format!(
            "GetSleepInfo reply too short: {} bytes (expected 4)",
            reply.data.len()
        )));
    };
    let raw = [*b0, *b1, *b2, *b3];
    let parsed = parse_sleep_info(&raw)?;
    Ok((raw, parsed))
}

fn read_accessory_raw(session: &HidSession) -> Result<(u16, u8, AccessoryMode)> {
    let size_reply = session.read_frame(Command::GetAppDefineSize, 10, 0, 0)?;
    let app_define_size = parse_app_define_size(&size_reply.data)?;
    validate_app_define_bounds(ACCESSORY_APP_DEFINE_ADDR, app_define_size)?;

    let acc_reply = session.read_frame(Command::GetAppDefine, 1, ACCESSORY_APP_DEFINE_ADDR, 0)?;
    let [acc_byte, ..] = acc_reply.data.as_slice() else {
        return Err(Error::Protocol(
            "GetAppDefine reply empty (expected 1 byte)".to_owned(),
        ));
    };
    Ok((app_define_size, *acc_byte, AccessoryMode::from(*acc_byte)))
}

fn push_sleep_diffs(diff: &mut Vec<FieldDiff>, before: SleepConfig, after: SleepConfig) {
    if before.auto_sleep_enabled != after.auto_sleep_enabled {
        diff.push(FieldDiff::new(
            "sleep.auto_sleep_enabled",
            before.auto_sleep_enabled.to_string(),
            after.auto_sleep_enabled.to_string(),
        ));
    }
    if before.level1_minutes != after.level1_minutes {
        diff.push(FieldDiff::new(
            "sleep.level1_minutes",
            before.level1_minutes.to_string(),
            after.level1_minutes.to_string(),
        ));
    }
    if before.level2_minutes != after.level2_minutes {
        diff.push(FieldDiff::new(
            "sleep.level2_minutes",
            before.level2_minutes.to_string(),
            after.level2_minutes.to_string(),
        ));
    }
    if before.reserved != after.reserved {
        diff.push(FieldDiff::new(
            "sleep.reserved",
            format!("0x{:02x}", before.reserved),
            format!("0x{:02x}", after.reserved),
        ));
    }
}

fn format_accessory_mode(mode: AccessoryMode) -> String {
    match mode {
        AccessoryMode::Knob => "knob".to_owned(),
        AccessoryMode::Button => "button".to_owned(),
        AccessoryMode::Unknown(raw) => format!("unknown(0x{raw:02x})"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::{BackupMetadata, list_backups};
    use crate::hid::{MockTransport, Transport};
    use crate::protocol::{FirmwareInfo, OsMode, REPORT_LEN, checksum};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_domain_settings")
                .join(format!("{label}-{}-{seq}", std::process::id()));
            fs::create_dir_all(&dir).map_err(|err| {
                Error::Backup(format!("create test dir {}: {err}", dir.display()))
            })?;
            Ok(Self(dir))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct SharedMock(Arc<Mutex<MockTransport>>);

    impl Transport for SharedMock {
        fn exchange(&mut self, request: &[u8; REPORT_LEN], expected_cmd: u8) -> Result<[u8; 64]> {
            self.0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .exchange(request, expected_cmd)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .reconnect()
        }
    }

    struct OverrideAppDefineSizeTransport {
        mock: Arc<Mutex<MockTransport>>,
        app_define_size: u16,
    }

    impl Transport for OverrideAppDefineSizeTransport {
        fn exchange(&mut self, request: &[u8; REPORT_LEN], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut guard = self
                .mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            let key = guard.active_session_key();
            let mut rep = guard.exchange(request, expected_cmd)?;
            drop(guard);

            if expected_cmd == Command::GetAppDefineSize.as_u8() {
                let [hi, lo] = self.app_define_size.to_be_bytes();
                if let Some(dst) = rep.get_mut(8..10) {
                    dst.copy_from_slice(&[hi ^ key, lo ^ key]);
                }
                let sum = checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .reconnect()
        }
    }

    fn count_opcode(opcodes: &[u8], target: u8) -> usize {
        opcodes
            .iter()
            .fold(0usize, |acc, &cmd| acc + usize::from(cmd == target))
    }

    #[test]
    fn get_settings_reads_sleep_and_accessory_across_presets() -> Result<()> {
        let session_2007 = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let snap_2007 = get_settings(&session_2007)?;
        assert_eq!(
            snap_2007,
            SettingsSnapshot {
                sleep: SleepConfig {
                    auto_sleep_enabled: true,
                    level1_minutes: 6,
                    level2_minutes: 24,
                    reserved: 0x04,
                },
                accessory: AccessoryMode::Knob,
                app_define_size: 944,
            }
        );

        let session_10146 = HidSession::from_transport(MockTransport::fw_1_0_14_6());
        let snap_10146 = get_settings(&session_10146)?;
        assert_eq!(snap_10146.accessory, AccessoryMode::Button);
        assert_eq!(snap_10146.sleep.reserved, 0x04);
        Ok(())
    }

    #[test]
    fn update_settings_preserves_reserved_0x04_and_writes_5_byte_backup() -> Result<()> {
        let temp = TempDirGuard::new("preserve_04")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let patch = SettingsPatch {
            auto_sleep: Some(false),
            level1_minutes: Some(15),
            level2_minutes: Some(45),
            accessory: None,
        };
        let res = update_settings(&session, &store, &patch, false)?;
        assert!(res.applied);
        assert!(res.verified);
        assert_eq!(res.diff.len(), 3);
        let backup_id = res
            .backup_id
            .ok_or_else(|| Error::Backup("expected backup_id after apply".to_owned()))?;

        let record = store.load(&backup_id)?;
        assert_eq!(record.metadata.category, BackupCategory::Settings);
        assert_eq!(record.raw_bytes, vec![0x01, 0x06, 0x18, 0x04, 0x00]);

        let (sleep_bytes, acc_byte, set_app_count, set_sleep_count) = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            (
                guard.sleep_bytes(),
                guard.accessory_byte(),
                count_opcode(guard.tx_commands(), Command::SetAppDefine.as_u8()),
                count_opcode(guard.tx_commands(), Command::SetSleepCfg.as_u8()),
            )
        };
        assert_eq!(sleep_bytes, [0x00, 15, 45, 0x04]);
        assert_eq!(acc_byte, 0x00);
        assert_eq!(set_app_count, 0);
        assert_eq!(set_sleep_count, 1);

        let current = get_settings(&session)?;
        assert_eq!(
            current.sleep,
            SleepConfig {
                auto_sleep_enabled: false,
                level1_minutes: 15,
                level2_minutes: 45,
                reserved: 0x04,
            }
        );
        Ok(())
    }

    #[test]
    fn update_settings_enforces_5_to_127_bounds_and_independent_levels() -> Result<()> {
        let temp = TempDirGuard::new("sleep_bounds")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        for bad_l1 in [0u8, 4, 128, 255] {
            let err = update_settings(
                &session,
                &store,
                &SettingsPatch {
                    level1_minutes: Some(bad_l1),
                    ..Default::default()
                },
                false,
            );
            assert!(matches!(err, Err(Error::Validation(_))));
        }

        let bad_dry = update_settings(
            &session,
            &store,
            &SettingsPatch {
                level2_minutes: Some(128),
                ..Default::default()
            },
            true,
        );
        assert!(matches!(bad_dry, Err(Error::Validation(_))));
        assert!(list_backups(&store)?.is_empty());

        // level1=127 > level2=5 is valid because timers are independent.
        let ok = update_settings(
            &session,
            &store,
            &SettingsPatch {
                level1_minutes: Some(127),
                level2_minutes: Some(5),
                ..Default::default()
            },
            false,
        )?;
        assert!(ok.applied);
        assert!(ok.verified);
        assert_eq!(
            mock.lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .sleep_bytes(),
            [0x01, 127, 5, 0x04]
        );
        Ok(())
    }

    #[test]
    fn app_define_bounds_failure_on_0xfa_fails_closed() -> Result<()> {
        let temp = TempDirGuard::new("app_define_oob")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(OverrideAppDefineSizeTransport {
            mock: Arc::clone(&mock),
            app_define_size: ACCESSORY_APP_DEFINE_ADDR, // 168 == addr -> OOB
        });

        let get_err = get_settings(&session);
        assert!(matches!(get_err, Err(Error::Protocol(_))));

        let upd_err = update_settings(
            &session,
            &store,
            &SettingsPatch {
                accessory: Some(AccessoryMode::Button),
                ..Default::default()
            },
            false,
        );
        assert!(matches!(upd_err, Err(Error::Protocol(_))));
        assert!(list_backups(&store)?.is_empty());

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        assert_eq!(guard.accessory_byte(), 0x00);
        assert_eq!(
            count_opcode(guard.tx_commands(), Command::SetAppDefine.as_u8()),
            0
        );
        drop(guard);
        Ok(())
    }

    #[test]
    fn update_settings_toggles_knob_and_button_and_rejects_unknown() -> Result<()> {
        let temp = TempDirGuard::new("toggle_acc")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let to_button = update_settings(
            &session,
            &store,
            &SettingsPatch {
                accessory: Some(AccessoryMode::Button),
                ..Default::default()
            },
            false,
        )?;
        assert!(to_button.applied);
        assert!(to_button.verified);
        assert_eq!(
            to_button.diff,
            vec![FieldDiff::new("accessory", "knob", "button")]
        );
        assert_eq!(
            mock.lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .accessory_byte(),
            0x01
        );

        let to_knob = update_settings(
            &session,
            &store,
            &SettingsPatch {
                accessory: Some(AccessoryMode::Knob),
                ..Default::default()
            },
            false,
        )?;
        assert!(to_knob.applied);
        assert!(to_knob.verified);
        assert_eq!(
            to_knob.diff,
            vec![FieldDiff::new("accessory", "button", "knob")]
        );
        let (acc_byte, set_sleep_count, set_app_count) = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            (
                guard.accessory_byte(),
                count_opcode(guard.tx_commands(), Command::SetSleepCfg.as_u8()),
                count_opcode(guard.tx_commands(), Command::SetAppDefine.as_u8()),
            )
        };
        assert_eq!(acc_byte, 0x00);
        assert_eq!(set_sleep_count, 0);
        assert_eq!(set_app_count, 2);

        let bad_acc = update_settings(
            &session,
            &store,
            &SettingsPatch {
                accessory: Some(AccessoryMode::Unknown(0x02)),
                ..Default::default()
            },
            false,
        );
        assert!(matches!(bad_acc, Err(Error::Validation(_))));
        Ok(())
    }

    #[test]
    fn update_settings_handles_dry_run_and_unchanged_noop() -> Result<()> {
        let temp = TempDirGuard::new("dry_noop")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let empty_noop = update_settings(&session, &store, &SettingsPatch::default(), false)?;
        assert_eq!(empty_noop, MutationResult::unchanged());

        let same_noop = update_settings(
            &session,
            &store,
            &SettingsPatch {
                auto_sleep: Some(true),
                level1_minutes: Some(6),
                level2_minutes: Some(24),
                accessory: Some(AccessoryMode::Knob),
            },
            false,
        )?;
        assert_eq!(same_noop, MutationResult::unchanged());

        let dry = update_settings(
            &session,
            &store,
            &SettingsPatch {
                level1_minutes: Some(12),
                accessory: Some(AccessoryMode::Button),
                ..Default::default()
            },
            true,
        )?;
        assert!(!dry.applied);
        assert_eq!(dry.backup_id, None);
        assert!(!dry.verified);
        assert_eq!(dry.diff.len(), 2);
        assert!(list_backups(&store)?.is_empty());

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        assert_eq!(guard.sleep_bytes(), [0x01, 0x06, 0x18, 0x04]);
        assert_eq!(guard.accessory_byte(), 0x00);
        assert_eq!(
            count_opcode(guard.tx_commands(), Command::SetSleepCfg.as_u8()),
            0
        );
        assert_eq!(
            count_opcode(guard.tx_commands(), Command::SetAppDefine.as_u8()),
            0
        );
        drop(guard);
        Ok(())
    }

    #[test]
    fn unknown_firmware_fails_closed_for_get_and_update() -> Result<()> {
        let temp = TempDirGuard::new("unknown_fw")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::with_raw_firmware([
            9, 9, 9, 0xAA, 1, 0, 0, 0,
        ]));

        assert!(matches!(
            get_settings(&session),
            Err(Error::Firmware { .. })
        ));
        assert!(matches!(
            update_settings(
                &session,
                &store,
                &SettingsPatch {
                    level1_minutes: Some(10),
                    ..Default::default()
                },
                false,
            ),
            Err(Error::Firmware { .. })
        ));
        assert!(list_backups(&store)?.is_empty());
        Ok(())
    }

    #[test]
    fn restore_settings_from_backup_handles_5_byte_and_4_byte_records() -> Result<()> {
        let temp = TempDirGuard::new("restore")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let applied = update_settings(
            &session,
            &store,
            &SettingsPatch {
                level1_minutes: Some(20),
                accessory: Some(AccessoryMode::Button),
                ..Default::default()
            },
            false,
        )?;
        let backup_id = applied
            .backup_id
            .ok_or_else(|| Error::Backup("missing backup_id".to_owned()))?;
        let record_5b = store.load(&backup_id)?;

        // dry_run previews restore without modifying device.
        let dry_restore = restore_settings_from_backup(&session, &record_5b, true)?;
        assert!(!dry_restore.applied);
        assert!(!dry_restore.verified);
        assert_eq!(dry_restore.backup_id, None);
        assert_eq!(dry_restore.diff.len(), 2);
        let (dry_sleep, dry_acc) = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            (guard.sleep_bytes(), guard.accessory_byte())
        };
        assert_eq!(dry_sleep, [0x01, 20, 24, 0x04]);
        assert_eq!(dry_acc, 0x01);

        // Apply 5-byte restore and verify state + subsequent unchanged no-op.
        let restored = restore_settings_from_backup(&session, &record_5b, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert_eq!(restored.backup_id.as_deref(), Some(backup_id.as_str()));
        let (restored_sleep, restored_acc) = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            (guard.sleep_bytes(), guard.accessory_byte())
        };
        assert_eq!(restored_sleep, [0x01, 0x06, 0x18, 0x04]);
        assert_eq!(restored_acc, 0x00);
        assert_eq!(
            restore_settings_from_backup(&session, &record_5b, false)?,
            MutationResult::unchanged()
        );

        // Toggle accessory to Button, then restore a 4-byte sleep-only backup:
        // sleep changes while Button accessory remains intact.
        let _ = update_settings(
            &session,
            &store,
            &SettingsPatch {
                accessory: Some(AccessoryMode::Button),
                ..Default::default()
            },
            false,
        )?;
        let fw_2007 = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let meta_4b = store.save(
            BackupCategory::Settings,
            &fw_2007,
            OsMode::Mac,
            &[0x00, 12, 30, 0x04],
            serde_json::json!({}),
            None,
        )?;
        let record_4b = store.load(&meta_4b.backup_id)?;
        let restored_4b = restore_settings_from_backup(&session, &record_4b, false)?;
        assert!(restored_4b.applied);
        assert!(restored_4b.verified);
        assert_eq!(restored_4b.diff.len(), 3);
        let (restored_4b_sleep, restored_4b_acc) = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            (guard.sleep_bytes(), guard.accessory_byte())
        };
        assert_eq!(restored_4b_sleep, [0x00, 12, 30, 0x04]);
        assert_eq!(restored_4b_acc, 0x01);

        // Invalid payload length fails closed.
        let bad_record = BackupRecord {
            metadata: BackupMetadata {
                byte_len: 3,
                ..record_4b.metadata
            },
            snapshot: serde_json::json!({}),
            raw_bytes: vec![0x01, 0x06, 0x18],
        };
        assert!(matches!(
            restore_settings_from_backup(&session, &bad_record, false),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    #[test]
    fn restore_settings_rejects_wrong_category_firmware_and_os_mode() -> Result<()> {
        let temp = TempDirGuard::new("restore_guards")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let fw_2007 = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let fw_10166 = FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0])?;

        let wrong_cat_meta = store.save(
            BackupCategory::Lighting,
            &fw_2007,
            OsMode::Mac,
            &[0x01, 0x06, 0x18, 0x04, 0x00],
            serde_json::json!({}),
            None,
        )?;
        let wrong_cat = store.load(&wrong_cat_meta.backup_id)?;
        assert!(matches!(
            restore_settings_from_backup(&session, &wrong_cat, false),
            Err(Error::Backup(_))
        ));

        let wrong_fw_meta = store.save(
            BackupCategory::Settings,
            &fw_10166,
            OsMode::Mac,
            &[0x01, 0x06, 0x18, 0x04, 0x00],
            serde_json::json!({}),
            None,
        )?;
        let wrong_fw = store.load(&wrong_fw_meta.backup_id)?;
        assert!(matches!(
            restore_settings_from_backup(&session, &wrong_fw, false),
            Err(Error::Firmware { .. })
        ));

        let wrong_os_meta = store.save(
            BackupCategory::Settings,
            &fw_2007,
            OsMode::Windows,
            &[0x01, 0x06, 0x18, 0x04, 0x00],
            serde_json::json!({}),
            None,
        )?;
        let wrong_os = store.load(&wrong_os_meta.backup_id)?;
        assert!(matches!(
            restore_settings_from_backup(&session, &wrong_os, false),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    #[test]
    fn settings_snapshot_and_patch_serde_roundtrip() -> Result<()> {
        let snap = SettingsSnapshot {
            sleep: SleepConfig {
                auto_sleep_enabled: true,
                level1_minutes: 6,
                level2_minutes: 24,
                reserved: 0x04,
            },
            accessory: AccessoryMode::Knob,
            app_define_size: 944,
        };
        let snap_json = serde_json::to_string(&snap)
            .map_err(|err| Error::Validation(format!("serialize snapshot: {err}")))?;
        let decoded_snap: SettingsSnapshot = serde_json::from_str(&snap_json)
            .map_err(|err| Error::Validation(format!("deserialize snapshot: {err}")))?;
        assert_eq!(decoded_snap, snap);

        let patch_json = r#"{"level1_minutes":10,"accessory":"button"}"#;
        let decoded_patch: SettingsPatch = serde_json::from_str(patch_json)
            .map_err(|err| Error::Validation(format!("deserialize patch: {err}")))?;
        assert_eq!(
            decoded_patch,
            SettingsPatch {
                auto_sleep: None,
                level1_minutes: Some(10),
                level2_minutes: None,
                accessory: Some(AccessoryMode::Button),
            }
        );

        let unknown_snap = SettingsSnapshot {
            accessory: AccessoryMode::Unknown(7),
            ..snap
        };
        let unknown_json = serde_json::to_string(&unknown_snap)
            .map_err(|err| Error::Validation(format!("serialize unknown snapshot: {err}")))?;
        let decoded_unknown: SettingsSnapshot = serde_json::from_str(&unknown_json)
            .map_err(|err| Error::Validation(format!("deserialize unknown snapshot: {err}")))?;
        assert_eq!(decoded_unknown, unknown_snap);
        Ok(())
    }

    #[test]
    fn get_settings_refreshes_device_info_on_each_call() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let _ = get_settings(&session)?;
        let first_a1 = count_opcode(
            mock.lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .tx_commands(),
            Command::GetFirmwareInfo.as_u8(),
        );
        let _ = get_settings(&session)?;
        let second_a1 = count_opcode(
            mock.lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .tx_commands(),
            Command::GetFirmwareInfo.as_u8(),
        );
        assert_eq!(first_a1, 1);
        assert_eq!(second_a1, 2);
        Ok(())
    }
}
