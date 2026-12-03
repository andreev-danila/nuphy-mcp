pub mod backup;
pub mod keymap;
pub mod lighting;
pub mod macros;
pub mod settings;

pub use backup::{
    BackupCategory, BackupMetadata, BackupRecord, BackupStore, default_backup_dir,
    format_utc_compact, format_utc_iso8601, sha256_hex,
};
pub use keymap::{
    KeyBinding, KeymapLayerView, KeymapPatch, KeymapView, KnobLayerBinding, ResetKeymapScope,
    get_keymap, reset_keymap_layer, update_keymap,
};
pub use lighting::{
    LightingPatch, LightingView, MainLightingPatch, MainLightingView, PerKeyColorSpec,
    PerKeyRgbView, PerKeyTarget, ShapeLightingPatch, ShapeLightingView, SideLightingPatch,
    SideLightingView, get_lighting, restore_lighting, set_lighting, set_per_key_rgb,
};
pub use macros::{DeleteMacroResult, MacroRegionView, delete_macro, list_macros, upsert_macro};
pub use settings::{SettingsPatch, SettingsSnapshot, get_settings, update_settings};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hid::{DeviceSessionInfo, HidSession};
use crate::protocol::OsMode;

/// Single field-level change recorded before and after a domain mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDiff {
    pub field: String,
    pub before: String,
    pub after: String,
}

impl FieldDiff {
    /// Construct a [`FieldDiff`] from field name and before/after representations.
    pub fn new(
        field: impl Into<String>,
        before: impl Into<String>,
        after: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            before: before.into(),
            after: after.into(),
        }
    }
}

/// Standard mutation envelope returned by all mutating domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationResult {
    pub applied: bool,
    pub backup_id: Option<String>,
    pub diff: Vec<FieldDiff>,
    pub verified: bool,
}

impl MutationResult {
    /// Result when the requested target already matches current hardware state.
    pub const fn unchanged() -> Self {
        Self {
            applied: false,
            backup_id: None,
            diff: Vec::new(),
            verified: true,
        }
    }

    /// Result when `dry_run: true` validated and previewed changes without writing or backing up.
    pub const fn dry_run(diff: Vec<FieldDiff>) -> Self {
        Self {
            applied: false,
            backup_id: None,
            diff,
            verified: false,
        }
    }

    /// Result after an applied mutation with backup creation and read-back verification.
    pub const fn applied(backup_id: Option<String>, diff: Vec<FieldDiff>, verified: bool) -> Self {
        Self {
            applied: true,
            backup_id,
            diff,
            verified,
        }
    }
}

/// Prepared mutation plan returned by [`RmwOperation::prepare`].
pub struct PreparedRmw<T> {
    pub diff: Vec<FieldDiff>,
    pub backup_category: BackupCategory,
    pub backup_os_mode: OsMode,
    pub backup_raw_bytes: Vec<u8>,
    pub backup_snapshot: serde_json::Value,
    pub backup_note: Option<String>,
    pub target: T,
}

/// Shared 8-step read-modify-write safety pipeline contract for domain mutations.
pub trait RmwOperation {
    /// Current hardware state read in Step 3.
    type State;
    /// Validated target state produced in Step 4, written in Step 7, and verified in Step 8.
    type Target;

    /// Step 2b: Fail closed if device capabilities or geometry do not support this mutation.
    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()>;

    /// Step 3: Read current hardware state via `session`.
    fn read_current(&self, session: &HidSession, info: &DeviceSessionInfo) -> Result<Self::State>;

    /// Step 4: Validate parameters, compute `diff`, and build backup payload + write `target`.
    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current: Self::State,
    ) -> Result<PreparedRmw<Self::Target>>;

    /// Step 7: Execute HID write(s) for `target`.
    fn write(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()>;

    /// Step 8: Read back from hardware and verify it matches `target` (fail closed with `Error::Protocol`).
    fn verify(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()>;

    /// Optional Step 8 override returning whether read-back could independently observe all
    /// written bytes (`true` when verified, `false` when device acknowledged but live monitor
    /// cannot observe a non-active buffer). Defaults to calling [`RmwOperation::verify`].
    fn verify_status(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<bool> {
        self.verify(session, info, target).map(|()| true)
    }
}

/// Execute the mandatory 8-step RMW safety pipeline under [`HidSession::with_rmw_lock`]:
/// 1. Acquire `rmw_lock`
/// 2. Refresh `0xA1` + `0xA0` and run fail-closed capability gate
/// 3. Read current hardware state
/// 4. Validate + compute diff; return [`MutationResult::unchanged()`] if `diff.is_empty()`
/// 5. Return [`MutationResult::dry_run`] if `dry_run` is `true` (zero backups, zero writes)
/// 6. Atomically save backup via [`BackupStore::save`]
/// 7. Execute HID write(s)
/// 8. Read back from device and verify target matches (failing closed on mismatch)
pub fn execute_rmw<Op: RmwOperation>(
    session: &HidSession,
    store: &BackupStore,
    dry_run: bool,
    op: &Op,
) -> Result<MutationResult> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        op.check_capabilities(&info)?;

        let current = op.read_current(session, &info)?;
        let plan = op.prepare(&info, current)?;
        if plan.diff.is_empty() {
            return Ok(MutationResult::unchanged());
        }
        if dry_run {
            return Ok(MutationResult::dry_run(plan.diff));
        }

        let metadata = store.save(
            plan.backup_category,
            &info.firmware,
            plan.backup_os_mode,
            &plan.backup_raw_bytes,
            plan.backup_snapshot,
            plan.backup_note,
        )?;

        op.write(session, &info, &plan.target)?;
        let verified = op.verify_status(session, &info, &plan.target)?;

        Ok(MutationResult::applied(
            Some(metadata.backup_id),
            plan.diff,
            verified,
        ))
    })
}

/// Verify read-back hardware bytes against expected target bytes, failing closed with `Error::Protocol`.
pub fn verify_read_back_bytes(label: &str, expected: &[u8], actual: &[u8]) -> Result<()> {
    if expected.len() != actual.len() {
        return Err(Error::Protocol(format!(
            "{label} read-back length mismatch: expected {} bytes, got {} bytes",
            expected.len(),
            actual.len()
        )));
    }
    if let Some((idx, (exp, act))) = expected
        .iter()
        .zip(actual.iter())
        .enumerate()
        .find(|(_, (a, b))| a != b)
    {
        return Err(Error::Protocol(format!(
            "{label} read-back mismatch at byte {idx}: expected 0x{exp:02x}, got 0x{act:02x}"
        )));
    }
    Ok(())
}

/// Coherent full device snapshot read under a single `HidSession::with_rmw_lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStateSnapshot {
    pub info: DeviceSessionInfo,
    pub settings: SettingsSnapshot,
    pub lighting: LightingView,
    pub modified_key_count: usize,
    pub active_macro_count: usize,
}

/// Read combined device info, settings, lighting, modified key count, and active macro count
/// coherently under a single `HidSession::with_rmw_lock` with one `refresh_device_info()` call.
pub fn get_device_state(session: &HidSession) -> Result<DeviceStateSnapshot> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        let settings = settings::get_settings_in_lock(session, &info)?;
        let lighting = lighting::get_lighting_in_lock(session, &info, None)?;
        let keymap = keymap::get_keymap_in_lock(session, &info, None, true)?;
        let active_macro_count = if info.capabilities.supports_macros {
            macros::list_macros_in_lock(session, &info, None)?
                .slots
                .len()
        } else {
            0
        };
        Ok(DeviceStateSnapshot {
            info,
            settings,
            lighting,
            modified_key_count: keymap.total_changed_count,
            active_macro_count,
        })
    })
}

/// List all backups recorded in `store`, newest first.
pub fn list_backups(store: &BackupStore) -> Result<Vec<BackupMetadata>> {
    store.list()
}

/// Restore a previously saved backup after verifying firmware version, OS mode, and SHA-256.
pub fn restore_backup(
    session: &HidSession,
    store: &BackupStore,
    backup_id: &str,
    dry_run: bool,
) -> Result<MutationResult> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        let _ = info.base.mode.known_handle()?;
        let record = store.load_for_restore(backup_id, &info.firmware, info.base.mode)?;
        match record.metadata.category {
            BackupCategory::Keymap => {
                keymap::restore_keymap_record_in_lock(session, &info, &record, dry_run)
            }
            BackupCategory::Lighting => {
                lighting::restore_lighting_from_backup(session, store, &info, &record, dry_run)
            }
            BackupCategory::PerKeyRgb => lighting::restore_per_key_rgb_from_backup(
                session, store, &info, &record, dry_run,
            ),
            BackupCategory::Settings => {
                settings::restore_settings_from_backup(session, &record, dry_run)
            }
            BackupCategory::Macros => macros::restore_macros_from_backup(session, &record, dry_run),
            BackupCategory::Full => Err(Error::Validation(
                "full multi-category backup restore is not supported; restore individual category backups"
                    .to_owned(),
            )),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::hid::{MockTransport, Transport};
    use crate::protocol::Command;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_domain_mod")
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
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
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

    struct TestSleepOp {
        new_level1: u8,
        corrupt_verify: bool,
        require_decorative: bool,
    }

    impl RmwOperation for TestSleepOp {
        type State = Vec<u8>;
        type Target = Vec<u8>;

        fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
            if self.require_decorative {
                info.capabilities
                    .require_decorative_lighting(&info.firmware)?;
            }
            info.capabilities.require_sleep_config(&info.firmware)
        }

        fn read_current(
            &self,
            session: &HidSession,
            _info: &DeviceSessionInfo,
        ) -> Result<Self::State> {
            Ok(session.read_frame(Command::GetSleepInfo, 4, 0, 0)?.data)
        }

        fn prepare(
            &self,
            info: &DeviceSessionInfo,
            current: Self::State,
        ) -> Result<PreparedRmw<Self::Target>> {
            let mut next = current.clone();
            let prev_l1 = current.get(1).copied().unwrap_or(0);
            if let Some(slot) = next.get_mut(1) {
                *slot = self.new_level1;
            }
            let diff = if prev_l1 == self.new_level1 {
                Vec::new()
            } else {
                vec![FieldDiff::new(
                    "sleep.level1_minutes",
                    prev_l1.to_string(),
                    self.new_level1.to_string(),
                )]
            };
            Ok(PreparedRmw {
                diff,
                backup_category: BackupCategory::Settings,
                backup_os_mode: info.base.mode,
                backup_raw_bytes: current,
                backup_snapshot: serde_json::json!({ "level1_minutes": prev_l1 }),
                backup_note: Some("test-sleep".to_owned()),
                target: next,
            })
        }

        fn write(
            &self,
            session: &HidSession,
            _info: &DeviceSessionInfo,
            target: &Self::Target,
        ) -> Result<()> {
            let _ = session.write_frame(Command::SetSleepCfg, 0, 0, target)?;
            Ok(())
        }

        fn verify(
            &self,
            session: &HidSession,
            _info: &DeviceSessionInfo,
            target: &Self::Target,
        ) -> Result<()> {
            let actual = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?.data;
            let expected = if self.corrupt_verify {
                vec![0xFF; 4]
            } else {
                target.clone()
            };
            verify_read_back_bytes("sleep", &expected, &actual)
        }
    }

    #[test]
    fn execute_rmw_handles_unchanged_dry_run_applied_and_fail_closed_cases() -> Result<()> {
        let temp = TempDirGuard::new("rmw")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_1_0_16_6()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        // Capability gate fails closed before any write or backup.
        let cap_err = execute_rmw(
            &session,
            &store,
            false,
            &TestSleepOp {
                new_level1: 9,
                corrupt_verify: false,
                require_decorative: true,
            },
        );
        assert!(matches!(cap_err, Err(Error::Firmware { .. })));
        assert!(list_backups(&store)?.is_empty());

        // Unchanged returns unchanged() with zero backups and zero writes.
        let unchanged = execute_rmw(
            &session,
            &store,
            false,
            &TestSleepOp {
                new_level1: 6,
                corrupt_verify: false,
                require_decorative: false,
            },
        )?;
        assert_eq!(unchanged, MutationResult::unchanged());
        assert!(list_backups(&store)?.is_empty());

        // dry_run returns diff with zero backups and zero writes.
        let dry = execute_rmw(
            &session,
            &store,
            true,
            &TestSleepOp {
                new_level1: 10,
                corrupt_verify: false,
                require_decorative: false,
            },
        )?;
        assert!(!dry.applied);
        assert_eq!(dry.backup_id, None);
        assert!(!dry.verified);
        assert_eq!(dry.diff.len(), 1);
        assert!(list_backups(&store)?.is_empty());
        assert_eq!(
            mock.lock()
                .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
                .sleep_bytes(),
            [1, 6, 24, 4]
        );

        // Apply creates backup, writes, and verifies read-back.
        let applied = execute_rmw(
            &session,
            &store,
            false,
            &TestSleepOp {
                new_level1: 10,
                corrupt_verify: false,
                require_decorative: false,
            },
        )?;
        assert!(applied.applied);
        assert!(applied.verified);
        assert!(applied.backup_id.is_some());
        assert_eq!(list_backups(&store)?.len(), 1);
        assert_eq!(
            mock.lock()
                .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
                .sleep_bytes(),
            [1, 10, 24, 4]
        );

        // Read-back mismatch fails closed with Error::Protocol.
        let verify_err = execute_rmw(
            &session,
            &store,
            false,
            &TestSleepOp {
                new_level1: 12,
                corrupt_verify: true,
                require_decorative: false,
            },
        );
        assert!(matches!(verify_err, Err(Error::Protocol(_))));
        Ok(())
    }

    #[test]
    fn restore_backup_enforces_guards_and_rejects_full_category() -> Result<()> {
        let temp = TempDirGuard::new("restore_guards")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let fw_2007 = crate::protocol::FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let fw_10166 = crate::protocol::FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0])?;

        let meta_full = store.save(
            BackupCategory::Full,
            &fw_2007,
            OsMode::Mac,
            &[0u8; 4],
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_backup(&session, &store, &meta_full.backup_id, false),
            Err(Error::Validation(_))
        ));

        let meta_wrong_fw = store.save(
            BackupCategory::Settings,
            &fw_10166,
            OsMode::Mac,
            &[1, 6, 24, 4, 0],
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_backup(&session, &store, &meta_wrong_fw.backup_id, false),
            Err(Error::Firmware { .. })
        ));

        let meta_wrong_mode = store.save(
            BackupCategory::Settings,
            &fw_2007,
            OsMode::Windows,
            &[1, 6, 24, 4, 0],
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_backup(&session, &store, &meta_wrong_mode.backup_id, false),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    fn verify_restore_cycle(
        session: &HidSession,
        store: &BackupStore,
        backup_id: &str,
        expected_backups: usize,
    ) -> Result<MutationResult> {
        let dry = restore_backup(session, store, backup_id, true)?;
        assert!(!dry.applied);
        assert!(!dry.verified);
        assert_eq!(dry.backup_id, None);
        assert!(!dry.diff.is_empty());
        assert_eq!(list_backups(store)?.len(), expected_backups);

        let restored = restore_backup(session, store, backup_id, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert_eq!(restored.backup_id.as_deref(), Some(backup_id));
        assert!(!restored.diff.is_empty());
        assert_eq!(list_backups(store)?.len(), expected_backups);

        let noop = restore_backup(session, store, backup_id, false)?;
        assert_eq!(noop, MutationResult::unchanged());
        assert_eq!(list_backups(store)?.len(), expected_backups);
        Ok(restored)
    }

    #[test]
    fn list_backups_and_restore_backup_roundtrip_keymap_lighting_and_per_key_rgb() -> Result<()> {
        let temp = TempDirGuard::new("restore_k_l_pk")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        // 1. Keymap
        let initial_km = get_keymap(&session, Some("mac.base"), false)?;
        let km_res = update_keymap(
            &session,
            &store,
            &[KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "CAPS".to_owned(),
                action: "KC_LCTL".to_owned(),
            }],
            false,
        )?;
        let km_id = km_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing keymap backup_id".to_owned()))?;
        let _ = verify_restore_cycle(&session, &store, &km_id, 1)?;
        assert_eq!(get_keymap(&session, Some("mac.base"), false)?, initial_km);

        // 2. Lighting
        let initial_light = get_lighting(&session, None)?;
        let light_res = set_lighting(
            &session,
            &store,
            &LightingPatch {
                side: Some(SideLightingPatch {
                    effect: Some("Static".to_owned()),
                    brightness: Some(20),
                    color: Some("#0044ff".to_owned()),
                    ..SideLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        let light_id = light_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing lighting backup_id".to_owned()))?;
        let _ = verify_restore_cycle(&session, &store, &light_id, 2)?;
        assert_eq!(get_lighting(&session, None)?, initial_light);

        // 3. PerKeyRgb
        let pk_res = set_per_key_rgb(
            &session,
            &store,
            &[PerKeyColorSpec::key("ESC", "#ff1122")],
            None,
            false,
        )?;
        let pk_id = pk_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing per_key_rgb backup_id".to_owned()))?;
        let _ = verify_restore_cycle(&session, &store, &pk_id, 3)?;
        assert_eq!(get_lighting(&session, None)?, initial_light);

        let listed = list_backups(&store)?;
        assert_eq!(listed.len(), 3);
        assert_eq!(
            listed.first().map(|m| m.category),
            Some(BackupCategory::PerKeyRgb)
        );
        assert_eq!(
            listed.get(1).map(|m| m.category),
            Some(BackupCategory::Lighting)
        );
        assert_eq!(
            listed.get(2).map(|m| m.category),
            Some(BackupCategory::Keymap)
        );
        Ok(())
    }

    #[test]
    fn list_backups_and_restore_backup_roundtrip_settings_and_macros() -> Result<()> {
        let temp = TempDirGuard::new("restore_s_m")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        // 4. Settings
        let initial_settings = get_settings(&session)?;
        let set_res = update_settings(
            &session,
            &store,
            &SettingsPatch {
                level1_minutes: Some(11),
                accessory: Some(crate::protocol::AccessoryMode::Button),
                ..SettingsPatch::default()
            },
            false,
        )?;
        let set_id = set_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing settings backup_id".to_owned()))?;
        let _ = verify_restore_cycle(&session, &store, &set_id, 1)?;
        assert_eq!(get_settings(&session)?, initial_settings);

        // 5. Macros
        let initial_macros = list_macros(&session, None)?;
        let macro_res = upsert_macro(
            &session,
            &store,
            0,
            &[crate::protocol::macros::MacroStep::Tap {
                key: "KC_A".to_owned(),
                delay_ms: 10,
            }],
            false,
        )?;
        let macro_id = macro_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing macros backup_id".to_owned()))?;
        let _ = verify_restore_cycle(&session, &store, &macro_id, 2)?;
        assert_eq!(list_macros(&session, None)?, initial_macros);

        let listed = list_backups(&store)?;
        assert_eq!(listed.len(), 2);
        assert_eq!(
            listed.first().map(|m| m.category),
            Some(BackupCategory::Macros)
        );
        assert_eq!(
            listed.get(1).map(|m| m.category),
            Some(BackupCategory::Settings)
        );
        Ok(())
    }

    #[test]
    fn get_device_state_refreshes_once_under_single_lock_and_tracks_mutations() -> Result<()> {
        let temp = TempDirGuard::new("device_state_coherent")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let snap0 = get_device_state(&session)?;
        assert_eq!(snap0.info.firmware.version, "2.0.0.7");
        assert_eq!(snap0.modified_key_count, 0);
        assert_eq!(snap0.active_macro_count, 0);
        let a1_count = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
            .tx_commands()
            .iter()
            .fold(0usize, |acc, &c| {
                acc + usize::from(c == Command::GetFirmwareInfo.as_u8())
            });
        assert_eq!(
            a1_count, 1,
            "get_device_state must refresh device info exactly once"
        );

        let _ = update_keymap(
            &session,
            &store,
            &[KeymapPatch {
                layer: "mac.fn3".to_owned(),
                key: "F12".to_owned(),
                action: "MUTE".to_owned(),
            }],
            false,
        )?;
        let _ = upsert_macro(
            &session,
            &store,
            4,
            &[crate::protocol::macros::MacroStep::Tap {
                key: "KC_A".to_owned(),
                delay_ms: 10,
            }],
            false,
        )?;

        let snap1 = get_device_state(&session)?;
        assert_eq!(snap1.modified_key_count, 1);
        assert_eq!(snap1.active_macro_count, 1);
        Ok(())
    }
}
