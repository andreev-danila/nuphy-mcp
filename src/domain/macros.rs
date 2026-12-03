//! Safe read-modify-write macro management domain services (`list_macros`, `upsert_macro`, `delete_macro`).

use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::domain::{
    BackupCategory, BackupRecord, BackupStore, FieldDiff, MutationResult, PreparedRmw,
    RmwOperation, execute_rmw, verify_read_back_bytes,
};
use crate::error::{Error, Result};
use crate::hid::{DeviceSessionInfo, HidSession};
use crate::protocol::macros::{
    MACRO_MAX_ACTIONS, MACRO_REGION_BYTES, MACRO_SLOTS, MacroAction, MacroKeyReference, MacroSlot,
    MacroStep, compile_macro_steps, encode_macro_region, find_macro_references_in_keymap,
    format_macro_keycode, parse_macro_region,
};
use crate::protocol::{Command, MAX_PAYLOAD_LEN, OsMode};

const KEYMAP_BYTES: usize = 1568;

/// Decoded onboard macro region and action-pool capacity for one OS profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroRegionView {
    pub os_mode: OsMode,
    pub slots: Vec<MacroSlot>,
    pub used_actions: usize,
    pub free_actions: usize,
    pub max_actions: usize,
}

/// Result of [`delete_macro`], including any keymap slots still referencing `[0x77, macro_id]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteMacroResult {
    pub mutation: MutationResult,
    pub referencing_keys: Vec<MacroKeyReference>,
}

/// Read and decode all active macros and remaining pool capacity for `mode_override` or active OS mode.
pub fn list_macros(session: &HidSession, mode_override: Option<OsMode>) -> Result<MacroRegionView> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        list_macros_in_lock(session, &info, mode_override)
    })
}

pub(crate) fn list_macros_in_lock(
    session: &HidSession,
    info: &DeviceSessionInfo,
    mode_override: Option<OsMode>,
) -> Result<MacroRegionView> {
    info.capabilities.require_macros(&info.firmware)?;

    let os_mode = mode_override.unwrap_or(info.base.mode);
    let base_addr = macro_region_base_addr(os_mode)?;
    let raw = session.read_chunked(
        Command::GetMacro,
        base_addr,
        MACRO_REGION_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    let slots = parse_macro_region(&raw)?;
    let used_actions: usize = slots.iter().map(|slot| slot.actions.len()).sum();
    let free_actions = MACRO_MAX_ACTIONS.saturating_sub(used_actions);

    Ok(MacroRegionView {
        os_mode,
        slots,
        used_actions,
        free_actions,
        max_actions: MACRO_MAX_ACTIONS,
    })
}

/// Create or update `macro_id` (`0..=31`) in the active OS profile using the 8-step RMW pipeline.
pub fn upsert_macro(
    session: &HidSession,
    store: &BackupStore,
    macro_id: u8,
    steps: &[MacroStep],
    dry_run: bool,
) -> Result<MutationResult> {
    let op = UpsertMacroOp { macro_id, steps };
    execute_rmw(session, store, dry_run, &op)
}

/// Delete `macro_id` (`0..=31`) from the active OS profile and scan `0xB2` keymaps for dangling refs.
pub fn delete_macro(
    session: &HidSession,
    store: &BackupStore,
    macro_id: u8,
    dry_run: bool,
) -> Result<DeleteMacroResult> {
    validate_macro_id(macro_id)?;
    let op = DeleteMacroOp {
        macro_id,
        referencing_keys: Mutex::new(Vec::new()),
    };
    let mutation = execute_rmw(session, store, dry_run, &op)?;
    let referencing_keys = op
        .referencing_keys
        .lock()
        .map_err(|_| Error::Protocol("macro reference mutex poisoned".to_owned()))?
        .clone();
    Ok(DeleteMacroResult {
        mutation,
        referencing_keys,
    })
}

/// Restore a `2048`-byte [`BackupCategory::Macros`] backup for `backup.metadata.os_mode` via `0xC3`.
pub fn restore_macros_from_backup(
    session: &HidSession,
    backup: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    if backup.metadata.category != BackupCategory::Macros {
        return Err(Error::Backup(format!(
            "backup {} has category {:?}, expected {:?}",
            backup.metadata.backup_id,
            backup.metadata.category,
            BackupCategory::Macros
        )));
    }
    if backup.raw_bytes.len() != MACRO_REGION_BYTES {
        return Err(Error::Backup(format!(
            "macro backup {} must be {MACRO_REGION_BYTES} bytes, got {} bytes",
            backup.metadata.backup_id,
            backup.raw_bytes.len()
        )));
    }
    let target_slots = parse_macro_region(&backup.raw_bytes)?;

    let info = session.refresh_device_info()?;
    info.capabilities.require_macros(&info.firmware)?;

    if backup.metadata.firmware_version != info.firmware.version {
        return Err(Error::Firmware {
            firmware: info.firmware.version,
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

    let base_addr = macro_region_base_addr(backup.metadata.os_mode)?;
    let current_bytes = session.read_chunked(
        Command::GetMacro,
        base_addr,
        MACRO_REGION_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    let current_slots = parse_macro_region(&current_bytes)?;
    let diff = compute_region_diff(
        backup.metadata.os_mode,
        &current_bytes,
        &current_slots,
        &backup.raw_bytes,
        &target_slots,
    );

    if diff.is_empty() {
        return Ok(MutationResult::unchanged());
    }
    if dry_run {
        return Ok(MutationResult::dry_run(diff));
    }

    session.write_chunked(
        Command::SetMacro,
        base_addr,
        0,
        &backup.raw_bytes,
        MAX_PAYLOAD_LEN,
    )?;
    let actual = session.read_chunked(
        Command::GetMacro,
        base_addr,
        MACRO_REGION_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    verify_read_back_bytes("macros", &backup.raw_bytes, &actual)?;

    Ok(MutationResult::applied(
        Some(backup.metadata.backup_id.clone()),
        diff,
        true,
    ))
}

struct UpsertMacroOp<'a> {
    macro_id: u8,
    steps: &'a [MacroStep],
}

impl RmwOperation for UpsertMacroOp<'_> {
    type State = Vec<u8>;
    type Target = Vec<u8>;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        info.capabilities.require_macros(&info.firmware)?;
        let _ = info.base.mode.known_handle()?;
        Ok(())
    }

    fn read_current(&self, session: &HidSession, info: &DeviceSessionInfo) -> Result<Self::State> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        session.read_chunked(
            Command::GetMacro,
            base_addr,
            MACRO_REGION_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        validate_macro_id(self.macro_id)?;
        let new_actions = compile_macro_steps(self.steps)?;
        let current_slots = parse_macro_region(&current)?;

        let existing = current_slots.iter().find(|s| s.macro_id == self.macro_id);
        if existing.is_some_and(|slot| slot.actions == new_actions) {
            return Ok(PreparedRmw {
                diff: Vec::new(),
                backup_category: BackupCategory::Macros,
                backup_os_mode: info.base.mode,
                backup_raw_bytes: current,
                backup_snapshot: serde_json::json!({ "slots": current_slots }),
                backup_note: Some(format!("upsert macro {}", self.macro_id)),
                target: Vec::new(),
            });
        }

        let mut next_slots: Vec<MacroSlot> = current_slots
            .iter()
            .filter(|s| s.macro_id != self.macro_id)
            .cloned()
            .collect();
        let new_slot = MacroSlot {
            macro_id: self.macro_id,
            actions: new_actions,
        };
        next_slots.push(new_slot.clone());

        let encoded = encode_macro_region(&next_slots)?;
        let field = format!(
            "macros.{}.slot_{}",
            mode_slug(info.base.mode),
            self.macro_id
        );
        let diff = vec![FieldDiff::new(
            field,
            format_slot_summary(existing),
            format_slot_summary(Some(&new_slot)),
        )];

        Ok(PreparedRmw {
            diff,
            backup_category: BackupCategory::Macros,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current,
            backup_snapshot: serde_json::json!({ "slots": current_slots }),
            backup_note: Some(format!("upsert macro {}", self.macro_id)),
            target: encoded.to_vec(),
        })
    }

    fn write(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        session.write_chunked(Command::SetMacro, base_addr, 0, target, MAX_PAYLOAD_LEN)
    }

    fn verify(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        let actual = session.read_chunked(
            Command::GetMacro,
            base_addr,
            MACRO_REGION_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        verify_read_back_bytes("macros", target, &actual)
    }
}

struct DeleteMacroOp {
    macro_id: u8,
    referencing_keys: Mutex<Vec<MacroKeyReference>>,
}

impl RmwOperation for DeleteMacroOp {
    type State = Vec<u8>;
    type Target = Vec<u8>;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        info.capabilities.require_macros(&info.firmware)?;
        let _ = info.base.mode.known_handle()?;
        Ok(())
    }

    fn read_current(&self, session: &HidSession, info: &DeviceSessionInfo) -> Result<Self::State> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        let macro_bytes = session.read_chunked(
            Command::GetMacro,
            base_addr,
            MACRO_REGION_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        let keymap_bytes =
            session.read_chunked(Command::GetUseKeys, 0, KEYMAP_BYTES, 0, MAX_PAYLOAD_LEN)?;
        let refs = find_macro_references_in_keymap(&keymap_bytes, self.macro_id)?;
        let mut guard = self
            .referencing_keys
            .lock()
            .map_err(|_| Error::Protocol("macro reference mutex poisoned".to_owned()))?;
        *guard = refs;
        drop(guard);
        Ok(macro_bytes)
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        validate_macro_id(self.macro_id)?;
        let current_slots = parse_macro_region(&current)?;
        let existing = current_slots.iter().find(|s| s.macro_id == self.macro_id);

        let Some(existing_slot) = existing else {
            return Ok(PreparedRmw {
                diff: Vec::new(),
                backup_category: BackupCategory::Macros,
                backup_os_mode: info.base.mode,
                backup_raw_bytes: current,
                backup_snapshot: serde_json::json!({ "slots": current_slots }),
                backup_note: Some(format!("delete macro {}", self.macro_id)),
                target: Vec::new(),
            });
        };

        let remaining: Vec<MacroSlot> = current_slots
            .iter()
            .filter(|s| s.macro_id != self.macro_id)
            .cloned()
            .collect();
        let encoded = encode_macro_region(&remaining)?;
        let field = format!(
            "macros.{}.slot_{}",
            mode_slug(info.base.mode),
            self.macro_id
        );
        let diff = vec![FieldDiff::new(
            field,
            format_slot_summary(Some(existing_slot)),
            "empty",
        )];

        Ok(PreparedRmw {
            diff,
            backup_category: BackupCategory::Macros,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current,
            backup_snapshot: serde_json::json!({ "slots": current_slots }),
            backup_note: Some(format!("delete macro {}", self.macro_id)),
            target: encoded.to_vec(),
        })
    }

    fn write(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        session.write_chunked(Command::SetMacro, base_addr, 0, target, MAX_PAYLOAD_LEN)
    }

    fn verify(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let base_addr = macro_region_base_addr(info.base.mode)?;
        let actual = session.read_chunked(
            Command::GetMacro,
            base_addr,
            MACRO_REGION_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        verify_read_back_bytes("macros", target, &actual)
    }
}

fn validate_macro_id(macro_id: u8) -> Result<()> {
    if usize::from(macro_id) >= MACRO_SLOTS {
        return Err(Error::Validation(format!(
            "macro_id {macro_id} out of range (expected 0..={})",
            MACRO_SLOTS - 1
        )));
    }
    Ok(())
}

fn macro_region_base_addr(mode: OsMode) -> Result<u16> {
    let handle = mode.known_handle()?;
    let region_bytes = u16::try_from(MACRO_REGION_BYTES)
        .map_err(|_| Error::Protocol("macro region size exceeds u16".to_owned()))?;
    u16::from(handle)
        .checked_mul(region_bytes)
        .ok_or_else(|| Error::Protocol("macro region address overflow".to_owned()))
}

const fn mode_slug(mode: OsMode) -> &'static str {
    match mode {
        OsMode::Mac => "mac",
        OsMode::Windows => "windows",
        OsMode::Unknown(_) => "unknown",
    }
}

fn format_action(action: MacroAction) -> String {
    let dir = if action.key_down { "down" } else { "up" };
    let key = format_macro_keycode(action.keycode);
    format!("{dir}:{key}@{}ms", action.delay_ms)
}

fn format_slot_summary(slot: Option<&MacroSlot>) -> String {
    let Some(slot) = slot else {
        return "empty".to_owned();
    };
    let parts: Vec<String> = slot.actions.iter().copied().map(format_action).collect();
    format!("{} actions [{}]", slot.actions.len(), parts.join(", "))
}

fn compute_region_diff(
    mode: OsMode,
    current_bytes: &[u8],
    current_slots: &[MacroSlot],
    target_bytes: &[u8],
    target_slots: &[MacroSlot],
) -> Vec<FieldDiff> {
    if current_bytes == target_bytes {
        return Vec::new();
    }

    let slug = mode_slug(mode);
    let mut diffs = Vec::new();
    for slot_id in 0..MACRO_SLOTS {
        let id_u8 = u8::try_from(slot_id).unwrap_or(0);
        let before = current_slots.iter().find(|s| s.macro_id == id_u8);
        let after = target_slots.iter().find(|s| s.macro_id == id_u8);
        if before != after {
            diffs.push(FieldDiff::new(
                format!("macros.{slug}.slot_{slot_id}"),
                format_slot_summary(before),
                format_slot_summary(after),
            ));
        }
    }

    if diffs.is_empty() {
        diffs.push(FieldDiff::new(
            format!("macros.{slug}.region"),
            "non_canonical_raw_bytes",
            "restored_backup_bytes",
        ));
    }
    diffs
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::list_backups;
    use crate::hid::{MockTransport, Transport};
    use crate::protocol::encode_request;
    use crate::protocol::macros::{FLAG_IS_END, FLAG_PRESS_DOWN};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_domain_macros")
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

    #[test]
    fn list_macros_handles_mode0_sentinel_and_mode1_zero_regions() -> Result<()> {
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        let mac_view = list_macros(&session, None)?;
        assert_eq!(mac_view.os_mode, OsMode::Mac);
        assert!(mac_view.slots.is_empty());
        assert_eq!(mac_view.used_actions, 0);
        assert_eq!(mac_view.free_actions, MACRO_MAX_ACTIONS);
        assert_eq!(mac_view.max_actions, MACRO_MAX_ACTIONS);

        let win_view = list_macros(&session, Some(OsMode::Windows))?;
        assert_eq!(win_view.os_mode, OsMode::Windows);
        assert!(win_view.slots.is_empty());
        assert_eq!(win_view.free_actions, MACRO_MAX_ACTIONS);
        Ok(())
    }

    #[test]
    fn upsert_delete_dry_run_compaction_and_restore_roundtrip() -> Result<()> {
        let temp = TempDirGuard::new("lifecycle")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let steps_slot0 = vec![MacroStep::Tap {
            key: "KC_A".to_owned(),
            delay_ms: 10,
        }];
        let steps_slot2 = vec![MacroStep::Text {
            text: "Hi".to_owned(),
            delay_ms: 5,
        }];

        // Dry run creates no backup and leaves device empty.
        let dry = upsert_macro(&session, &store, 0, &steps_slot0, true)?;
        assert!(!dry.applied);
        assert_eq!(dry.backup_id, None);
        assert!(!dry.verified);
        assert_eq!(dry.diff.len(), 1);
        assert!(list_backups(&store)?.is_empty());
        assert!(list_macros(&session, None)?.slots.is_empty());

        // Apply slot 0 and slot 2.
        let res0 = upsert_macro(&session, &store, 0, &steps_slot0, false)?;
        assert!(res0.applied);
        assert!(res0.verified);
        let backup_before_slot0 = res0
            .backup_id
            .ok_or_else(|| Error::Backup("expected backup_id after upsert".to_owned()))?;

        let res2 = upsert_macro(&session, &store, 2, &steps_slot2, false)?;
        assert!(res2.applied);
        assert!(res2.verified);

        let view = list_macros(&session, None)?;
        assert_eq!(view.slots.len(), 2);
        assert_eq!(view.used_actions, 2 + 6);
        assert_eq!(view.free_actions, MACRO_MAX_ACTIONS - 8);

        // Idempotent upsert returns unchanged without creating a backup.
        let backup_count_before = list_backups(&store)?.len();
        let unchanged = upsert_macro(&session, &store, 0, &steps_slot0, false)?;
        assert_eq!(unchanged, MutationResult::unchanged());
        assert_eq!(list_backups(&store)?.len(), backup_count_before);

        // Bind slot 0 to keymap Layer 0 index 48 (`[0x77, 0x00]`) and delete slot 0 -> dangling ref reported & slot 2 compacted to offset 64!
        session.write_frame(Command::SetUseKeys, 96, 0, &[0x77, 0x00])?;

        let deleted = delete_macro(&session, &store, 0, false)?;
        assert!(deleted.mutation.applied);
        assert!(deleted.mutation.verified);
        assert_eq!(
            deleted.referencing_keys,
            vec![MacroKeyReference {
                layer: 0,
                layer_name: "mac.base".to_owned(),
                key_index: 48,
                key_name: "CAPS".to_owned(),
            }]
        );

        let after_delete = list_macros(&session, None)?;
        assert_eq!(after_delete.slots.len(), 1);
        assert_eq!(after_delete.slots.first().map(|s| s.macro_id), Some(2));
        // Slot 2 should have been compacted to pool offset 64.
        let ptr2_bytes = {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.macros().get(4..6).unwrap_or(&[]).to_vec()
        };
        assert_eq!(ptr2_bytes, 64u16.to_le_bytes());

        // Deleting already-empty slot 0 returns unchanged with referencing_keys still populated and no backup.
        let backups_before_noop = list_backups(&store)?.len();
        let delete_empty = delete_macro(&session, &store, 0, false)?;
        assert_eq!(delete_empty.mutation, MutationResult::unchanged());
        assert_eq!(delete_empty.referencing_keys.len(), 1);
        assert_eq!(list_backups(&store)?.len(), backups_before_noop);

        // Restore original empty region from backup_before_slot0 (dry_run first, then real).
        let backup_record = store.load(&backup_before_slot0)?;
        let dry_restore = restore_macros_from_backup(&session, &backup_record, true)?;
        assert!(!dry_restore.applied);
        assert!(!dry_restore.diff.is_empty());
        assert_eq!(list_macros(&session, None)?.slots.len(), 1);

        let restored = restore_macros_from_backup(&session, &backup_record, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert!(list_macros(&session, None)?.slots.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_invalid_inputs_pool_overflow_and_unknown_firmware() -> Result<()> {
        let temp = TempDirGuard::new("errors")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        // < 2 actions rejected.
        assert!(matches!(
            upsert_macro(
                &session,
                &store,
                0,
                &[MacroStep::KeyDown {
                    key: "KC_A".to_owned(),
                    delay_ms: 10
                }],
                false
            ),
            Err(Error::Validation(_))
        ));

        // Extended keycode rejected.
        assert!(matches!(
            upsert_macro(
                &session,
                &store,
                0,
                &[MacroStep::Tap {
                    key: "0x5221".to_owned(),
                    delay_ms: 10
                }],
                false
            ),
            Err(Error::Validation(_))
        ));

        // macro_id > 31 rejected.
        assert!(matches!(
            delete_macro(&session, &store, 32, false),
            Err(Error::Validation(_))
        ));

        // Pool overflow: fill 490 actions in slot 0, then try 10 actions in slot 1.
        let text_245 = "a".repeat(245); // 245 * 2 = 490 actions
        let ok_490 = upsert_macro(
            &session,
            &store,
            0,
            &[MacroStep::Text {
                text: text_245,
                delay_ms: 1,
            }],
            false,
        )?;
        assert!(ok_490.applied);

        let overflow = upsert_macro(
            &session,
            &store,
            1,
            &[MacroStep::Text {
                text: "abcde".to_owned(),
                delay_ms: 1,
            }],
            false,
        );
        assert!(matches!(overflow, Err(Error::Validation(_))));

        // Unknown firmware fails closed.
        let bad_fw_session = HidSession::from_transport(MockTransport::with_raw_firmware([
            9, 9, 9, 0xAA, 0, 0, 0, 0,
        ]));
        assert!(matches!(
            list_macros(&bad_fw_session, None),
            Err(Error::Firmware { .. })
        ));
        Ok(())
    }

    #[test]
    fn windows_mode_macros_write_and_read_at_offset_2048_ignoring_stale_tail() -> Result<()> {
        let temp = TempDirGuard::new("win_mode")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(
            MockTransport::fw_2_0_0_7().with_os_mode(OsMode::Windows),
        ));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        // Inject stale non-zero bytes in Windows macro pool (offset 2048 + 64..) while header is 0x0000.
        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            let stale_req = encode_request(
                Command::SetMacro.as_u8(),
                4,
                2048 + 64,
                0,
                &[0x10, 0x00, FLAG_PRESS_DOWN | FLAG_IS_END, 0x05],
                0,
            )?;
            let _ = guard.exchange(&stale_req, Command::SetMacro.as_u8())?;
        }
        assert!(list_macros(&session, None)?.slots.is_empty());

        let res = upsert_macro(
            &session,
            &store,
            5,
            &[MacroStep::Tap {
                key: "KC_B".to_owned(),
                delay_ms: 12,
            }],
            false,
        )?;
        assert!(res.applied);
        assert!(res.verified);

        let win_view = list_macros(&session, None)?;
        assert_eq!(win_view.os_mode, OsMode::Windows);
        assert_eq!(win_view.slots.len(), 1);
        assert_eq!(win_view.slots.first().map(|s| s.macro_id), Some(5));

        // Mac mode (offset 0) must remain completely untouched.
        let mac_view = list_macros(&session, Some(OsMode::Mac))?;
        assert!(mac_view.slots.is_empty());
        Ok(())
    }

    #[test]
    fn restore_macros_validates_category_length_firmware_and_os_mode() -> Result<()> {
        let temp = TempDirGuard::new("restore_guards")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let fw_2007 = crate::protocol::FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let fw_10166 = crate::protocol::FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0])?;
        let valid_empty = encode_macro_region(&[])?;

        let wrong_cat_meta = store.save(
            BackupCategory::Settings,
            &fw_2007,
            OsMode::Mac,
            &valid_empty,
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_macros_from_backup(&session, &store.load(&wrong_cat_meta.backup_id)?, false),
            Err(Error::Backup(_))
        ));

        let wrong_len_meta = store.save(
            BackupCategory::Macros,
            &fw_2007,
            OsMode::Mac,
            &[0u8; 64],
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_macros_from_backup(&session, &store.load(&wrong_len_meta.backup_id)?, false),
            Err(Error::Backup(_))
        ));

        let wrong_fw_meta = store.save(
            BackupCategory::Macros,
            &fw_10166,
            OsMode::Mac,
            &valid_empty,
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_macros_from_backup(&session, &store.load(&wrong_fw_meta.backup_id)?, false),
            Err(Error::Firmware { .. })
        ));

        let wrong_mode_meta = store.save(
            BackupCategory::Macros,
            &fw_2007,
            OsMode::Windows,
            &valid_empty,
            serde_json::json!({}),
            None,
        )?;
        assert!(matches!(
            restore_macros_from_backup(&session, &store.load(&wrong_mode_meta.backup_id)?, false),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    #[test]
    fn delete_macro_reports_human_key_names_when_bound_via_update_keymap() -> Result<()> {
        let temp = TempDirGuard::new("human_refs")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        let upserted = upsert_macro(
            &session,
            &store,
            1,
            &[MacroStep::Tap {
                key: "KC_C".to_owned(),
                delay_ms: 10,
            }],
            false,
        )?;
        assert!(upserted.applied);

        let bound = crate::domain::keymap::update_keymap(
            &session,
            &store,
            &[
                crate::domain::keymap::KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "KC_CAPS".to_owned(),
                    action: "MACRO(1)".to_owned(),
                },
                crate::domain::keymap::KeymapPatch {
                    layer: "mac.fn1".to_owned(),
                    key: "KNOB_PRESS".to_owned(),
                    action: "MACRO(1)".to_owned(),
                },
            ],
            false,
        )?;
        assert!(bound.applied);
        assert!(bound.verified);

        let deleted = delete_macro(&session, &store, 1, false)?;
        assert!(deleted.mutation.applied);
        assert!(deleted.mutation.verified);
        assert_eq!(
            deleted.referencing_keys,
            vec![
                MacroKeyReference {
                    layer: 0,
                    layer_name: "mac.base".to_owned(),
                    key_index: 48,
                    key_name: "CAPS".to_owned(),
                },
                MacroKeyReference {
                    layer: 1,
                    layer_name: "mac.fn1".to_owned(),
                    key_index: 60,
                    key_name: "KNOB_PRESS".to_owned(),
                },
            ]
        );
        Ok(())
    }
}
