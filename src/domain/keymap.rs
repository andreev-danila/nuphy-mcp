//! Safe read-modify-write keymap domain services (`get_keymap`, `update_keymap`, `reset_keymap_layer`).

use serde::{Deserialize, Serialize};

use crate::domain::{
    BackupCategory, BackupRecord, BackupStore, FieldDiff, MutationResult, PreparedRmw,
    RmwOperation, execute_rmw, verify_read_back_bytes,
};
use crate::error::{Error, Result};
use crate::hid::{DeviceSessionInfo, HidSession};
use crate::protocol::keymap::{
    KEYMAP_LAYERS, KNOB_CCW_INDEX, KNOB_CW_INDEX, KNOB_PRESS_INDEX, LAYER_BYTE_LEN,
    LAYERS_PER_MODE, SLOTS_PER_LAYER, TOTAL_KEYMAP_BYTES, build_restore_layers_payload,
    encode_keymap_bytes, format_keycode, layer_name, layer_os_mode, parse_keycode,
    parse_keymap_bytes, parse_layer, position_by_index, position_by_name,
};
use crate::protocol::{Command, MAX_PAYLOAD_LEN, OsMode};

/// Decoded single keymap slot binding alongside its factory default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub index: usize,
    pub key_name: String,
    pub row: Option<u8>,
    pub col: Option<u8>,
    pub keycode_hex: String,
    pub keycode_name: String,
    pub default_keycode_hex: String,
    pub default_keycode_name: String,
    pub changed: bool,
}

/// Rotary encoder and press bindings for one layer (`KNOB_PRESS`, `KNOB_CCW`, `KNOB_CW`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnobLayerBinding {
    pub layer_index: u8,
    pub layer_name: String,
    pub press: KeyBinding,
    pub ccw: KeyBinding,
    pub cw: KeyBinding,
}

/// Decoded single keymap layer with bindings and diff count vs factory defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeymapLayerView {
    pub layer_index: u8,
    pub layer_name: String,
    pub os_mode: OsMode,
    pub keys: Vec<KeyBinding>,
    pub changed_count: usize,
}

/// Read-only view of keymap layers, knob bindings, and diffs vs factory defaults (`0xB1` vs `0xB2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeymapView {
    pub active_os_mode: OsMode,
    pub total_changed_count: usize,
    pub layers: Vec<KeymapLayerView>,
    pub knob_bindings: Vec<KnobLayerBinding>,
}

/// Single key remap entry in a batch [`update_keymap`] call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeymapPatch {
    pub layer: String,
    pub key: String,
    pub action: String,
}

/// Target scope for [`reset_keymap_layer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetKeymapScope {
    Layer(u8),
    Mac,
    Windows,
    All,
}

impl ResetKeymapScope {
    /// Parse a reset scope (`"mac"`, `"windows"`, `"all"`, or a layer name/index).
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.eq_ignore_ascii_case("mac") {
            return Ok(Self::Mac);
        }
        if trimmed.eq_ignore_ascii_case("windows") || trimmed.eq_ignore_ascii_case("win") {
            return Ok(Self::Windows);
        }
        if trimmed.eq_ignore_ascii_case("all") {
            return Ok(Self::All);
        }
        parse_layer(trimmed).map(Self::Layer)
    }

    fn layer_range(self) -> Result<(u8, u8)> {
        let count_u8 = u8::try_from(LAYERS_PER_MODE)
            .map_err(|_| Error::Validation("invalid layers per mode".to_owned()))?;
        let total_u8 = u8::try_from(KEYMAP_LAYERS)
            .map_err(|_| Error::Validation("invalid total layer count".to_owned()))?;
        match self {
            Self::Layer(layer) => {
                if usize::from(layer) >= KEYMAP_LAYERS {
                    return Err(Error::Validation(format!(
                        "layer index {layer} out of range 0..=7"
                    )));
                }
                Ok((layer, 1))
            }
            Self::Mac => Ok((0, count_u8)),
            Self::Windows => Ok((count_u8, count_u8)),
            Self::All => Ok((0, total_u8)),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Layer(layer) => {
                layer_name(layer).map_or_else(|| format!("layer_{layer}"), ToOwned::to_owned)
            }
            Self::Mac => "mac".to_owned(),
            Self::Windows => "windows".to_owned(),
            Self::All => "all".to_owned(),
        }
    }
}

fn validate_keymap_device(info: &DeviceSessionInfo) -> Result<()> {
    if usize::from(info.base.layer_count) != KEYMAP_LAYERS
        || info.base.layer_byte_len() != LAYER_BYTE_LEN
    {
        return Err(Error::Firmware {
            firmware: info.firmware.version.clone(),
            reason: format!(
                "unsupported keymap geometry: {} layers x {} bytes (expected {KEYMAP_LAYERS} x {LAYER_BYTE_LEN})",
                info.base.layer_count,
                info.base.layer_byte_len()
            ),
        });
    }
    Ok(())
}

fn build_key_binding(index: usize, active_code: u16, default_code: u16) -> Result<KeyBinding> {
    let pos = position_by_index(index)
        .ok_or_else(|| Error::Protocol(format!("keymap slot index {index} out of range 0..=97")))?;
    Ok(KeyBinding {
        index,
        key_name: pos.name.to_owned(),
        row: pos.row,
        col: pos.col,
        keycode_hex: format!("0x{active_code:04x}"),
        keycode_name: format_keycode(active_code),
        default_keycode_hex: format!("0x{default_code:04x}"),
        default_keycode_name: format_keycode(default_code),
        changed: active_code != default_code,
    })
}

/// Read `0xB1` factory defaults and `0xB2` active keymaps (`1568`B each) and compute diffs.
pub fn get_keymap(
    session: &HidSession,
    layer_filter: Option<&str>,
    changed_only: bool,
) -> Result<KeymapView> {
    let filter_idx = layer_filter.map(parse_layer).transpose()?;
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        get_keymap_in_lock(session, &info, filter_idx, changed_only)
    })
}

pub(crate) fn get_keymap_in_lock(
    session: &HidSession,
    info: &DeviceSessionInfo,
    filter_idx: Option<u8>,
    changed_only: bool,
) -> Result<KeymapView> {
    validate_keymap_device(info)?;

    let default_bytes = session.read_chunked(
        Command::GetDefaultKeys,
        0,
        TOTAL_KEYMAP_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    let active_bytes = session.read_chunked(
        Command::GetUseKeys,
        0,
        TOTAL_KEYMAP_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;

    let default_layers = parse_keymap_bytes(&default_bytes)?;
    let active_layers = parse_keymap_bytes(&active_bytes)?;

    let mut total_changed_count = 0usize;
    let mut layers = Vec::new();
    let mut knob_bindings = Vec::new();

    for (idx, (active_layer, default_layer)) in
        active_layers.iter().zip(default_layers.iter()).enumerate()
    {
        let layer_idx = u8::try_from(idx)
            .map_err(|_| Error::Protocol(format!("layer index {idx} exceeds u8")))?;
        let layer_changed = count_layer_changes(active_layer, default_layer);
        total_changed_count += layer_changed;

        if filter_idx.is_some_and(|target| target != layer_idx) {
            continue;
        }
        let l_name = layer_name(layer_idx)
            .ok_or_else(|| Error::Protocol(format!("missing name for layer {layer_idx}")))?;
        let os_mode = layer_os_mode(layer_idx)?;
        let keys = collect_layer_bindings(active_layer, default_layer, changed_only)?;
        knob_bindings.push(build_knob_layer_binding(
            layer_idx,
            l_name,
            active_layer,
            default_layer,
        )?);
        layers.push(KeymapLayerView {
            layer_index: layer_idx,
            layer_name: l_name.to_owned(),
            os_mode,
            keys,
            changed_count: layer_changed,
        });
    }

    Ok(KeymapView {
        active_os_mode: info.base.mode,
        total_changed_count,
        layers,
        knob_bindings,
    })
}

fn count_layer_changes(
    active_layer: &[u16; SLOTS_PER_LAYER],
    default_layer: &[u16; SLOTS_PER_LAYER],
) -> usize {
    active_layer
        .iter()
        .zip(default_layer.iter())
        .enumerate()
        .filter(|(slot_idx, (act, def))| {
            let is_unused = position_by_index(*slot_idx).is_some_and(|p| p.is_unused);
            (*act != *def) && (!is_unused || **act != 0)
        })
        .count()
}

fn collect_layer_bindings(
    active_layer: &[u16; SLOTS_PER_LAYER],
    default_layer: &[u16; SLOTS_PER_LAYER],
    changed_only: bool,
) -> Result<Vec<KeyBinding>> {
    let mut keys = Vec::new();
    for (slot_idx, (&act, &def)) in active_layer.iter().zip(default_layer.iter()).enumerate() {
        let is_unused = position_by_index(slot_idx).is_some_and(|p| p.is_unused);
        let changed = act != def;
        if is_unused && !changed {
            continue;
        }
        if !changed_only || changed {
            keys.push(build_key_binding(slot_idx, act, def)?);
        }
    }
    Ok(keys)
}

fn build_knob_layer_binding(
    layer_idx: u8,
    l_name: &str,
    active_layer: &[u16; SLOTS_PER_LAYER],
    default_layer: &[u16; SLOTS_PER_LAYER],
) -> Result<KnobLayerBinding> {
    let press_act = active_layer.get(KNOB_PRESS_INDEX).copied().unwrap_or(0);
    let press_def = default_layer.get(KNOB_PRESS_INDEX).copied().unwrap_or(0);
    let left_rot_act = active_layer.get(KNOB_CCW_INDEX).copied().unwrap_or(0);
    let left_rot_def = default_layer.get(KNOB_CCW_INDEX).copied().unwrap_or(0);
    let right_rot_act = active_layer.get(KNOB_CW_INDEX).copied().unwrap_or(0);
    let right_rot_def = default_layer.get(KNOB_CW_INDEX).copied().unwrap_or(0);

    Ok(KnobLayerBinding {
        layer_index: layer_idx,
        layer_name: l_name.to_owned(),
        press: build_key_binding(KNOB_PRESS_INDEX, press_act, press_def)?,
        ccw: build_key_binding(KNOB_CCW_INDEX, left_rot_act, left_rot_def)?,
        cw: build_key_binding(KNOB_CW_INDEX, right_rot_act, right_rot_def)?,
    })
}

fn diff_layer_range(
    before_layers: &[[u16; SLOTS_PER_LAYER]],
    after_layers: &[[u16; SLOTS_PER_LAYER]],
    start_layer: usize,
    end_layer: usize,
) -> Result<Vec<FieldDiff>> {
    let mut diff = Vec::new();
    for layer_idx in start_layer..end_layer {
        let before_layer = before_layers
            .get(layer_idx)
            .ok_or_else(|| Error::Protocol(format!("missing before layer {layer_idx}")))?;
        let after_layer = after_layers
            .get(layer_idx)
            .ok_or_else(|| Error::Protocol(format!("missing after layer {layer_idx}")))?;
        let l_u8 = u8::try_from(layer_idx)
            .map_err(|_| Error::Protocol(format!("layer index {layer_idx} exceeds u8")))?;
        let l_name = layer_name(l_u8)
            .ok_or_else(|| Error::Protocol(format!("missing name for layer {layer_idx}")))?;

        for (slot_idx, (&before_code, &after_code)) in
            before_layer.iter().zip(after_layer.iter()).enumerate()
        {
            if before_code != after_code {
                let key_name = position_by_index(slot_idx).map_or("UNKNOWN", |p| p.name);
                diff.push(FieldDiff::new(
                    format!("{l_name}.{key_name}"),
                    format!("{} (0x{before_code:04x})", format_keycode(before_code)),
                    format!("{} (0x{after_code:04x})", format_keycode(after_code)),
                ));
            }
        }
    }
    Ok(diff)
}

fn coalesce_changed_write_segments(
    before_bytes: &[u8],
    after_bytes: &[u8],
) -> Result<Vec<(u16, Vec<u8>)>> {
    let mut segments: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut current_start: Option<usize> = None;
    let mut current_buf: Vec<u8> = Vec::new();

    for (pair_idx, (before_pair, after_pair)) in before_bytes
        .chunks_exact(2)
        .zip(after_bytes.chunks_exact(2))
        .enumerate()
    {
        let byte_addr = pair_idx * 2;
        if before_pair != after_pair {
            if current_start.is_none() {
                current_start = Some(byte_addr);
            }
            current_buf.extend_from_slice(after_pair);
        } else if let Some(start) = current_start.take() {
            let addr = u16::try_from(start)
                .map_err(|_| Error::Validation(format!("segment addr {start} exceeds u16")))?;
            segments.push((addr, std::mem::take(&mut current_buf)));
        }
    }
    if let Some(start) = current_start {
        let addr = u16::try_from(start)
            .map_err(|_| Error::Validation(format!("segment addr {start} exceeds u16")))?;
        segments.push((addr, current_buf));
    }
    Ok(segments)
}

struct UpdateKeymapOp<'a> {
    updates: &'a [KeymapPatch],
}

struct UpdateKeymapTarget {
    segments: Vec<(u16, Vec<u8>)>,
    expected_bytes: Vec<u8>,
}

impl RmwOperation for UpdateKeymapOp<'_> {
    type State = Vec<u8>;
    type Target = UpdateKeymapTarget;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        validate_keymap_device(info)
    }

    fn read_current(&self, session: &HidSession, _info: &DeviceSessionInfo) -> Result<Self::State> {
        session.read_chunked(
            Command::GetUseKeys,
            0,
            TOTAL_KEYMAP_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current_bytes: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        let current_layers = parse_keymap_bytes(&current_bytes)?;
        let mut next_layers = current_layers.clone();

        for patch in self.updates {
            let layer_idx = usize::from(parse_layer(&patch.layer)?);
            let pos = position_by_name(&patch.key).ok_or_else(|| {
                Error::Validation(format!("unknown key position '{}'", patch.key))
            })?;
            if pos.is_unused {
                return Err(Error::Validation(format!(
                    "key position '{}' (index {}) is an unused matrix gap and cannot be remapped",
                    pos.name, pos.index
                )));
            }
            let code = parse_keycode(&patch.action)?;
            let target_layer = next_layers
                .get_mut(layer_idx)
                .ok_or_else(|| Error::Validation(format!("layer {layer_idx} out of range")))?;
            let slot = target_layer.get_mut(pos.index).ok_or_else(|| {
                Error::Validation(format!("slot index {} out of range", pos.index))
            })?;
            *slot = code;
        }

        let diff = diff_layer_range(&current_layers, &next_layers, 0, next_layers.len())?;
        let expected_bytes = encode_keymap_bytes(&next_layers)?;
        let segments = coalesce_changed_write_segments(&current_bytes, &expected_bytes)?;

        let snapshot = serde_json::json!({
            "layer_count": KEYMAP_LAYERS,
            "slots_per_layer": SLOTS_PER_LAYER,
            "pending_diff": &diff,
        });

        Ok(PreparedRmw {
            backup_note: Some(format!("update {} keymap binding(s)", diff.len())),
            diff,
            backup_category: BackupCategory::Keymap,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current_bytes,
            backup_snapshot: snapshot,
            target: UpdateKeymapTarget {
                segments,
                expected_bytes,
            },
        })
    }

    fn write(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        for (addr, payload) in &target.segments {
            session.write_chunked(Command::SetUseKeys, *addr, 0, payload, MAX_PAYLOAD_LEN)?;
        }
        Ok(())
    }

    fn verify(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let actual_bytes = session.read_chunked(
            Command::GetUseKeys,
            0,
            TOTAL_KEYMAP_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        verify_read_back_bytes("keymap", &target.expected_bytes, &actual_bytes)
    }
}

/// Safely remap one or more keymap/knob slots using the 8-step RMW pipeline (`0xB2` -> backup -> `0xB3` -> verify).
pub fn update_keymap(
    session: &HidSession,
    store: &BackupStore,
    updates: &[KeymapPatch],
    dry_run: bool,
) -> Result<MutationResult> {
    if updates.is_empty() {
        return Err(Error::Validation(
            "at least one keymap update is required".to_owned(),
        ));
    }
    execute_rmw(session, store, dry_run, &UpdateKeymapOp { updates })
}

struct ResetKeymapOp {
    scope: ResetKeymapScope,
    start_layer: u8,
    count: u8,
}

struct ResetKeymapState {
    default_bytes: Vec<u8>,
    active_bytes: Vec<u8>,
}

struct ResetKeymapTarget {
    addr: u16,
    payload: Vec<u8>,
    expected_bytes: Vec<u8>,
}

impl RmwOperation for ResetKeymapOp {
    type State = ResetKeymapState;
    type Target = ResetKeymapTarget;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        validate_keymap_device(info)
    }

    fn read_current(&self, session: &HidSession, _info: &DeviceSessionInfo) -> Result<Self::State> {
        let default_bytes = session.read_chunked(
            Command::GetDefaultKeys,
            0,
            TOTAL_KEYMAP_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        let active_bytes = session.read_chunked(
            Command::GetUseKeys,
            0,
            TOTAL_KEYMAP_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        Ok(ResetKeymapState {
            default_bytes,
            active_bytes,
        })
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        let default_layers = parse_keymap_bytes(&current.default_bytes)?;
        let active_layers = parse_keymap_bytes(&current.active_bytes)?;

        let start = usize::from(self.start_layer);
        let end = start + usize::from(self.count);
        let mut expected_layers = active_layers.clone();
        if let (Some(dst), Some(src)) = (
            expected_layers.get_mut(start..end),
            default_layers.get(start..end),
        ) {
            dst.copy_from_slice(src);
        }

        let diff = diff_layer_range(&active_layers, &expected_layers, start, end)?;
        let expected_bytes = encode_keymap_bytes(&expected_layers)?;
        let (addr, payload) = build_restore_layers_payload(self.start_layer, self.count)?;
        let snapshot = serde_json::json!({
            "reset_scope": self.scope.label(),
            "start_layer": self.start_layer,
            "layer_count": self.count,
            "pending_diff": &diff,
        });

        Ok(PreparedRmw {
            backup_note: Some(format!("reset keymap scope {}", self.scope.label())),
            diff,
            backup_category: BackupCategory::Keymap,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current.active_bytes,
            backup_snapshot: snapshot,
            target: ResetKeymapTarget {
                addr,
                payload,
                expected_bytes,
            },
        })
    }

    fn write(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let _ = session.write_frame(Command::RestoreUseLayers, target.addr, 0, &target.payload)?;
        Ok(())
    }

    fn verify(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let actual_bytes = session.read_chunked(
            Command::GetUseKeys,
            0,
            TOTAL_KEYMAP_BYTES,
            0,
            MAX_PAYLOAD_LEN,
        )?;
        verify_read_back_bytes("keymap reset", &target.expected_bytes, &actual_bytes)
    }
}

/// Restore selected keymap layers (`Layer(n)`, `Mac`, `Windows`, or `All`) to factory defaults (`0xB4`).
///
/// Rejects with [`Error::Validation`] if `!confirm && !dry_run`.
pub fn reset_keymap_layer(
    session: &HidSession,
    store: &BackupStore,
    scope: ResetKeymapScope,
    confirm: bool,
    dry_run: bool,
) -> Result<MutationResult> {
    if !confirm && !dry_run {
        return Err(Error::Validation(
            "reset_keymap_layer requires confirm=true unless dry_run=true".to_owned(),
        ));
    }
    let (start_layer, count) = scope.layer_range()?;
    execute_rmw(
        session,
        store,
        dry_run,
        &ResetKeymapOp {
            scope,
            start_layer,
            count,
        },
    )
}

/// Restore a [`BackupCategory::Keymap`] backup via `0xB3` chunked write with diff/dry-run/verification.
pub fn restore_keymap_from_backup(
    session: &HidSession,
    backup: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        restore_keymap_record_in_lock(session, &info, backup, dry_run)
    })
}

/// Inner keymap restore helper assuming `HidSession::with_rmw_lock` is already held by the caller.
pub fn restore_keymap_record_in_lock(
    session: &HidSession,
    info: &DeviceSessionInfo,
    backup: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    if backup.metadata.category != BackupCategory::Keymap {
        return Err(Error::Backup(format!(
            "backup {} has category {:?}, expected Keymap",
            backup.metadata.backup_id, backup.metadata.category
        )));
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
    validate_keymap_device(info)?;
    if backup.raw_bytes.len() != TOTAL_KEYMAP_BYTES {
        return Err(Error::Backup(format!(
            "keymap backup {} has {} bytes (expected {TOTAL_KEYMAP_BYTES})",
            backup.metadata.backup_id,
            backup.raw_bytes.len()
        )));
    }

    let target_layers = parse_keymap_bytes(&backup.raw_bytes)?;
    let current_bytes = session.read_chunked(
        Command::GetUseKeys,
        0,
        TOTAL_KEYMAP_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    let current_layers = parse_keymap_bytes(&current_bytes)?;
    let diff = diff_layer_range(&current_layers, &target_layers, 0, KEYMAP_LAYERS)?;
    if diff.is_empty() {
        return Ok(MutationResult::unchanged());
    }
    if dry_run {
        return Ok(MutationResult::dry_run(diff));
    }

    session.write_chunked(
        Command::SetUseKeys,
        0,
        0,
        &backup.raw_bytes,
        MAX_PAYLOAD_LEN,
    )?;
    let actual_bytes = session.read_chunked(
        Command::GetUseKeys,
        0,
        TOTAL_KEYMAP_BYTES,
        0,
        MAX_PAYLOAD_LEN,
    )?;
    verify_read_back_bytes("keymap restore", &backup.raw_bytes, &actual_bytes)?;

    Ok(MutationResult::applied(
        Some(backup.metadata.backup_id.clone()),
        diff,
        true,
    ))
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

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_domain_keymap")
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
    fn get_keymap_reads_8_layers_filters_and_reports_changed_only_diffs() -> Result<()> {
        let temp = TempDirGuard::new("get_keymap")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        let initial = get_keymap(&session, None, false)?;
        assert_eq!(initial.active_os_mode, OsMode::Mac);
        assert_eq!(initial.total_changed_count, 0);
        assert_eq!(initial.layers.len(), 8);
        assert_eq!(initial.knob_bindings.len(), 8);
        assert_eq!(initial.layers.first().map(|l| l.keys.len()), Some(86));

        let _ = update_keymap(
            &session,
            &store,
            &[
                KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "CAPS".to_owned(),
                    action: "FN_KC_MAC_GLOBOL".to_owned(),
                },
                KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "KNOB_CW".to_owned(),
                    action: "KC_BRIU".to_owned(),
                },
                KeymapPatch {
                    layer: "windows.fn2".to_owned(),
                    key: "RCTL".to_owned(),
                    action: "MO(6)".to_owned(),
                },
            ],
            false,
        )?;

        let changed_all = get_keymap(&session, None, true)?;
        assert_eq!(changed_all.total_changed_count, 3);
        assert_eq!(changed_all.layers.first().map(|l| l.keys.len()), Some(2));
        assert_eq!(changed_all.layers.get(6).map(|l| l.keys.len()), Some(1));

        let mac_base_only = get_keymap(&session, Some("mac.base"), true)?;
        assert_eq!(mac_base_only.total_changed_count, 3);
        assert_eq!(mac_base_only.layers.len(), 1);
        assert_eq!(mac_base_only.knob_bindings.len(), 1);
        assert_eq!(
            mac_base_only
                .knob_bindings
                .first()
                .map(|k| k.cw.keycode_name.as_str()),
            Some("KC_BRIU")
        );
        Ok(())
    }

    #[test]
    fn update_keymap_rejects_empty_and_unused_gaps_and_previews_dry_run() -> Result<()> {
        let temp = TempDirGuard::new("update_keymap_dry")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        assert!(matches!(
            update_keymap(&session, &store, &[], false),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            update_keymap(
                &session,
                &store,
                &[KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "UNUSED_0_15".to_owned(),
                    action: "KC_A".to_owned(),
                }],
                false,
            ),
            Err(Error::Validation(_))
        ));
        assert!(list_backups(&store)?.is_empty());

        let patches = [
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KC_CAPS_LOCK".to_owned(),
                action: "KC_ESC".to_owned(),
            },
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KNOB".to_owned(),
                action: "MACRO(3)".to_owned(),
            },
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KNOB_CCW".to_owned(),
                action: "KC_BRID".to_owned(),
            },
        ];

        let dry = update_keymap(&session, &store, &patches, true)?;
        assert!(!dry.applied);
        assert!(!dry.verified);
        assert_eq!(dry.backup_id, None);
        assert_eq!(dry.diff.len(), 3);
        assert!(list_backups(&store)?.is_empty());

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?;
        assert_eq!(guard.keymaps_use(), guard.keymaps_default());
        drop(guard);
        Ok(())
    }

    #[test]
    fn update_keymap_applies_batch_preserves_untouched_and_skips_unchanged() -> Result<()> {
        let temp = TempDirGuard::new("update_keymap_apply")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let patches = [
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KC_CAPS_LOCK".to_owned(),
                action: "KC_ESC".to_owned(),
            },
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KNOB".to_owned(),
                action: "MACRO(3)".to_owned(),
            },
            KeymapPatch {
                layer: "mac.base".to_owned(),
                key: "KNOB_CCW".to_owned(),
                action: "KC_BRID".to_owned(),
            },
        ];

        let applied = update_keymap(&session, &store, &patches, false)?;
        assert!(applied.applied);
        assert!(applied.verified);
        assert!(applied.backup_id.is_some());
        assert_eq!(applied.diff.len(), 3);
        assert_eq!(list_backups(&store)?.len(), 1);

        let tx_before = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
            .tx_count();
        let unchanged = update_keymap(&session, &store, &patches, false)?;
        assert_eq!(unchanged, MutationResult::unchanged());
        assert_eq!(list_backups(&store)?.len(), 1);
        let tx_after = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
            .tx_count();
        assert_eq!(tx_after - tx_before, 30);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?;
        let after_layers = parse_keymap_bytes(guard.keymaps_use())?;
        let default_layers = parse_keymap_bytes(guard.keymaps_default())?;
        drop(guard);
        assert_eq!(
            after_layers.first().and_then(|l| l.get(48)).copied(),
            Some(0x0029)
        );
        assert_eq!(
            after_layers.first().and_then(|l| l.get(49)).copied(),
            Some(0x0004)
        );
        assert_eq!(
            after_layers.first().and_then(|l| l.get(60)).copied(),
            Some(0x7703)
        );
        assert_eq!(
            after_layers.first().and_then(|l| l.get(96)).copied(),
            Some(0x00BE)
        );
        assert_eq!(after_layers.get(4), default_layers.get(4));
        Ok(())
    }

    #[test]
    fn reset_keymap_layer_requires_confirm_preserves_other_layers_and_restores_backup() -> Result<()>
    {
        let temp = TempDirGuard::new("reset_and_restore")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        // Modify Mac layer 0 and Windows layer 4.
        let first_mutation = update_keymap(
            &session,
            &store,
            &[
                KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "CAPS".to_owned(),
                    action: "KC_ESC".to_owned(),
                },
                KeymapPatch {
                    layer: "windows.base".to_owned(),
                    key: "F4".to_owned(),
                    action: "KC_MUTE".to_owned(),
                },
            ],
            false,
        )?;
        let factory_backup_id = first_mutation
            .backup_id
            .ok_or_else(|| Error::Backup("missing backup_id".to_owned()))?;

        // Must reject reset when confirm=false && dry_run=false.
        assert!(matches!(
            reset_keymap_layer(&session, &store, ResetKeymapScope::Mac, false, false),
            Err(Error::Validation(_))
        ));

        // Dry run works even with confirm=false and writes nothing.
        let dry_reset = reset_keymap_layer(&session, &store, ResetKeymapScope::Mac, false, true)?;
        assert!(!dry_reset.applied);
        assert_eq!(dry_reset.diff.len(), 1);

        // Reset Mac layers only -> Mac layer 0 returns to default, Windows layer 4 stays modified!
        let reset_mac = reset_keymap_layer(&session, &store, ResetKeymapScope::Mac, true, false)?;
        assert!(reset_mac.applied);
        assert!(reset_mac.verified);
        let pre_reset_backup_id = reset_mac
            .backup_id
            .ok_or_else(|| Error::Backup("missing pre-reset backup_id".to_owned()))?;

        let view_after_mac_reset = get_keymap(&session, None, true)?;
        assert_eq!(view_after_mac_reset.total_changed_count, 1);
        assert_eq!(
            view_after_mac_reset.layers.get(4).map(|l| l.changed_count),
            Some(1)
        );

        // Restore pre-reset backup via restore_keymap_from_backup -> both Mac and Windows remaps come back!
        let pre_reset_record = store.load(&pre_reset_backup_id)?;
        let dry_restore = restore_keymap_from_backup(&session, &pre_reset_record, true)?;
        assert!(!dry_restore.applied);
        assert_eq!(dry_restore.diff.len(), 1);

        let restored = restore_keymap_from_backup(&session, &pre_reset_record, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert_eq!(get_keymap(&session, None, true)?.total_changed_count, 2);

        // Restore original factory backup -> zero diffs left.
        let orig_record = store.load(&factory_backup_id)?;
        let restored_orig = restore_keymap_from_backup(&session, &orig_record, false)?;
        assert!(restored_orig.applied);
        assert!(restored_orig.verified);
        assert_eq!(get_keymap(&session, None, true)?.total_changed_count, 0);

        // Unchanged restore short-circuits cleanly.
        let unchanged_restore = restore_keymap_from_backup(&session, &orig_record, false)?;
        assert_eq!(unchanged_restore, MutationResult::unchanged());
        Ok(())
    }

    #[test]
    fn keymap_operations_fail_closed_on_unknown_firmware_and_invalid_backup() -> Result<()> {
        let temp = TempDirGuard::new("fail_closed")?;
        let store = BackupStore::new(temp.path());

        let unknown_session = HidSession::from_transport(MockTransport::with_raw_firmware([
            9, 9, 9, 0xAA, 0, 0, 0, 0,
        ]));
        assert!(matches!(
            get_keymap(&unknown_session, None, false),
            Err(Error::Firmware { .. })
        ));
        assert!(matches!(
            update_keymap(
                &unknown_session,
                &store,
                &[KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: "CAPS".to_owned(),
                    action: "KC_ESC".to_owned(),
                }],
                false,
            ),
            Err(Error::Firmware { .. })
        ));
        assert!(list_backups(&store)?.is_empty());

        // Validate wrong category & wrong firmware rejection on restore_keymap_from_backup.
        let valid_session = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let fw_2007 = crate::protocol::FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let fw_10166 = crate::protocol::FirmwareInfo::parse(&[16, 0, 1, 0xAA, 6, 0])?;

        let wrong_cat = store.save(
            BackupCategory::Settings,
            &fw_2007,
            OsMode::Mac,
            &[1, 6, 24, 4, 0],
            serde_json::json!({}),
            None,
        )?;
        let wrong_cat_rec = store.load(&wrong_cat.backup_id)?;
        assert!(matches!(
            restore_keymap_from_backup(&valid_session, &wrong_cat_rec, false),
            Err(Error::Backup(_))
        ));

        let wrong_fw = store.save(
            BackupCategory::Keymap,
            &fw_10166,
            OsMode::Mac,
            &vec![0u8; TOTAL_KEYMAP_BYTES],
            serde_json::json!({}),
            None,
        )?;
        let wrong_fw_rec = store.load(&wrong_fw.backup_id)?;
        assert!(matches!(
            restore_keymap_from_backup(&valid_session, &wrong_fw_rec, false),
            Err(Error::Firmware { .. })
        ));
        Ok(())
    }

    #[test]
    fn update_keymap_handles_multi_chunk_contiguous_batch_over_56_bytes() -> Result<()> {
        let temp = TempDirGuard::new("multi_chunk")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        // Remap 30 consecutive keys in layer 2 (mac.fn2) -> 60 bytes (> 56B frame limit).
        let mut patches = Vec::new();
        for idx in 0..30usize {
            let pos = position_by_index(idx)
                .ok_or_else(|| Error::Validation("missing test pos".to_owned()))?;
            if pos.is_unused {
                continue;
            }
            patches.push(KeymapPatch {
                layer: "mac.fn2".to_owned(),
                key: pos.name.to_owned(),
                action: "KC_F13".to_owned(),
            });
        }
        let res = update_keymap(&session, &store, &patches, false)?;
        assert!(res.applied);
        assert!(res.verified);
        assert_eq!(res.diff.len(), patches.len());

        let view = get_keymap(&session, Some("mac.fn2"), true)?;
        assert_eq!(
            view.layers.first().map(|l| l.changed_count),
            Some(patches.len())
        );
        Ok(())
    }

    struct StaggeredKeymapTransport {
        mock: Arc<Mutex<MockTransport>>,
        in_write_tx: Arc<Mutex<Option<std::sync::mpsc::Sender<()>>>>,
        delay: std::time::Duration,
    }

    impl Transport for StaggeredKeymapTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let rep = {
                let mut guard = self
                    .mock
                    .lock()
                    .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
                guard.exchange(request, expected_cmd)?
            };
            if expected_cmd == Command::SetUseKeys.as_u8() {
                let maybe_tx = self
                    .in_write_tx
                    .lock()
                    .map_err(|_| Error::Protocol("test signal mutex poisoned".to_owned()))?
                    .take();
                if let Some(tx) = maybe_tx {
                    let _ = tx.send(());
                }
                std::thread::sleep(self.delay);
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

    #[test]
    fn concurrent_get_keymap_during_multi_segment_update_keymap_never_sees_torn_read() -> Result<()>
    {
        let temp = TempDirGuard::new("concurrent_keymap_torn")?;
        let store = BackupStore::new(temp.path());
        let (in_write_tx, in_write_rx) = std::sync::mpsc::channel();
        let transport = StaggeredKeymapTransport {
            mock: Arc::new(Mutex::new(MockTransport::fw_2_0_0_7())),
            in_write_tx: Arc::new(Mutex::new(Some(in_write_tx))),
            delay: std::time::Duration::from_millis(2),
        };
        let session = HidSession::from_transport(transport);

        // 16 non-adjacent slots in mac.base -> 16 separate 0xB3 segments.
        let mut patches = Vec::new();
        let mut idx = 0usize;
        while patches.len() < 16 {
            if let Some(pos) = position_by_index(idx)
                && !pos.is_unused
            {
                patches.push(KeymapPatch {
                    layer: "mac.base".to_owned(),
                    key: pos.name.to_owned(),
                    action: "KC_F13".to_owned(),
                });
            }
            idx += 2;
        }
        let expected_count = patches.len();

        let (write_res, read_view) = std::thread::scope(|scope| {
            let writer_session = &session;
            let writer_store = &store;
            let writer_patches = &patches;
            let reader_session = &session;
            let writer = scope
                .spawn(move || update_keymap(writer_session, writer_store, writer_patches, false));
            let reader = scope.spawn(move || {
                in_write_rx
                    .recv()
                    .map_err(|_| Error::Protocol("writer exited before signaling".to_owned()))?;
                get_keymap(reader_session, Some("mac.base"), true)
            });
            let w = writer
                .join()
                .map_err(|_| Error::Protocol("writer thread panicked".to_owned()))??;
            let r = reader
                .join()
                .map_err(|_| Error::Protocol("reader thread panicked".to_owned()))??;
            Ok::<(MutationResult, KeymapView), Error>((w, r))
        })?;

        assert!(write_res.applied);
        assert!(write_res.verified);
        assert_eq!(write_res.diff.len(), expected_count);
        assert!(
            read_view.total_changed_count == 0 || read_view.total_changed_count == expected_count,
            "concurrent get_keymap observed torn layer: {}/{expected_count} keys changed",
            read_view.total_changed_count
        );
        assert_eq!(read_view.total_changed_count, expected_count);
        Ok(())
    }
}
