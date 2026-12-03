//! Safe read-modify-write lighting and per-key RGB domain services.

use std::collections::BTreeMap;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::domain::{
    BackupCategory, BackupRecord, BackupStore, FieldDiff, MutationResult, PreparedRmw,
    RmwOperation, execute_rmw,
};
use crate::error::{Error, Result};
use crate::hid::{DeviceSessionInfo, HidSession};
use crate::protocol::lighting::{
    EFFECT_ID_PRESET_SHAPE, EFFECT_ID_SIGNAL_CUSTOM, LightSchema, LightState, LightWriteSegment,
    PER_KEY_LED_COUNT, PER_KEY_RGB_BYTES, ShapeLightState, diff_light_state_segments,
    encode_light_state, encode_per_key_rgb_table, encode_signal_color_batches, find_main_effect,
    find_main_effect_by_id, find_shape, find_shape_by_id, find_side_effect, find_side_effect_by_id,
    format_hex_rgb, is_rgb_to_mode_flag, key_name_to_led, matrix_index_to_led, parse_hex_rgb,
    parse_light_state_for_schema, parse_per_key_rgb_table, raw_speed_to_ui, row_col_to_led,
    side_led_to_led, ui_speed_to_raw, validate_brightness, validate_direction, validate_mode_flag,
    validate_palette, validate_shape_id,
};
use crate::protocol::{Command, OsMode, PER_KEY_RGB_CHUNK_LEN};

/// Read-only view of the main backlight channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainLightingView {
    pub effect_id: u8,
    pub effect_name: String,
    pub enum_name: String,
    pub brightness: u8,
    pub speed: u8,
    pub raw_speed: u8,
    pub direction: u8,
    pub mode_flag: u8,
    pub is_rgb: bool,
    pub palette: u8,
    pub color: String,
    pub rgb: [u8; 3],
}

/// Read-only view of the side lighting channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideLightingView {
    pub effect_id: u8,
    pub effect_name: String,
    pub enum_name: String,
    pub brightness: u8,
    pub speed: u8,
    pub raw_speed: u8,
    pub mode_flag: u8,
    pub is_rgb: bool,
    pub palette: u8,
    pub color: String,
    pub rgb: [u8; 3],
}

/// Read-only view of the 22-byte decorative preset shape channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeLightingView {
    pub shape_id: u8,
    pub shape_name: String,
    pub color: String,
    pub rgb: [u8; 3],
    pub speed: u8,
    pub raw_speed: u8,
}

/// Read-only view of the 104-LED per-key RGB color table (`0xD1` + `0xD2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerKeyRgbView {
    pub led_count: u8,
    pub non_black_count: usize,
    pub colors_hex: Vec<String>,
}

/// Complete lighting state snapshot for an OS profile (`0xD5`, plus `0xD1`/`0xD2` when supported).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingView {
    pub firmware_version: String,
    pub os_mode: OsMode,
    pub profile_handle: u8,
    pub schema: LightSchema,
    pub main: MainLightingView,
    pub side: SideLightingView,
    pub shape: Option<ShapeLightingView>,
    pub per_key_rgb: Option<PerKeyRgbView>,
    pub raw_hex: String,
}

/// Partial update fields for the main backlight channel (`bytes 0..9`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainLightingPatch {
    pub effect: Option<String>,
    pub effect_id: Option<u8>,
    pub brightness: Option<u8>,
    pub speed: Option<u8>,
    pub raw_speed: Option<u8>,
    pub direction: Option<u8>,
    pub mode_flag: Option<u8>,
    pub is_rgb: Option<bool>,
    pub palette: Option<u8>,
    pub color: Option<String>,
}

/// Partial update fields for the side lighting channel (`bytes 9..17`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideLightingPatch {
    pub effect: Option<String>,
    pub effect_id: Option<u8>,
    pub brightness: Option<u8>,
    pub speed: Option<u8>,
    pub raw_speed: Option<u8>,
    pub mode_flag: Option<u8>,
    pub is_rgb: Option<bool>,
    pub palette: Option<u8>,
    pub color: Option<String>,
}

/// Partial update fields for the 22-byte decorative preset shape channel (`bytes 17..22`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeLightingPatch {
    pub shape: Option<String>,
    pub shape_id: Option<u8>,
    pub color: Option<String>,
    pub speed: Option<u8>,
    pub raw_speed: Option<u8>,
}

/// Combined partial patch for `set_lighting` (`0xD5`/`0xD6` RMW).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightingPatch {
    pub main: Option<MainLightingPatch>,
    pub side: Option<SideLightingPatch>,
    pub shape: Option<ShapeLightingPatch>,
}

/// Target selector for a single per-key RGB LED update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerKeyTarget {
    KeyName(String),
    MatrixIndex(u8),
    RowCol { row: u8, col: u8 },
    SideLed(u8),
    LedIndex(u8),
}

/// Single key/LED color specification for `set_per_key_rgb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerKeyColorSpec {
    pub target: PerKeyTarget,
    pub color: String,
}

impl PerKeyColorSpec {
    /// Target an LED by key name (e.g. `"ESC"`, `"CAPS"`, `"KNOB_PRESS"`, `"KNOB_CCW"`, `"SIDE_0"`).
    pub fn key(name: impl Into<String>, color: impl Into<String>) -> Self {
        Self {
            target: PerKeyTarget::KeyName(name.into()),
            color: color.into(),
        }
    }

    /// Target an LED by Air75 V3 layer matrix index (`0..=97`).
    pub fn matrix_index(idx: u8, color: impl Into<String>) -> Self {
        Self {
            target: PerKeyTarget::MatrixIndex(idx),
            color: color.into(),
        }
    }

    /// Target an LED by `(row, col)` matrix coordinate (`row in 0..6, col in 0..16`).
    pub fn row_col(row: u8, col: u8, color: impl Into<String>) -> Self {
        Self {
            target: PerKeyTarget::RowCol { row, col },
            color: color.into(),
        }
    }

    /// Target one of the 20 side LEDs (`0..=19`, mapped to `led_idx 84..=103`).
    pub fn side_led(side_idx: u8, color: impl Into<String>) -> Self {
        Self {
            target: PerKeyTarget::SideLed(side_idx),
            color: color.into(),
        }
    }

    /// Target a raw physical LED index (`0..=103`).
    pub fn led_index(led_idx: u8, color: impl Into<String>) -> Self {
        Self {
            target: PerKeyTarget::LedIndex(led_idx),
            color: color.into(),
        }
    }
}

/// Read active lighting state (`0xD5`) and, if supported, per-key RGB colors (`0xD1`+`0xD2`).
pub fn get_lighting(session: &HidSession, mode_override: Option<OsMode>) -> Result<LightingView> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        get_lighting_in_lock(session, &info, mode_override)
    })
}

pub(crate) fn get_lighting_in_lock(
    session: &HidSession,
    info: &DeviceSessionInfo,
    mode_override: Option<OsMode>,
) -> Result<LightingView> {
    let os_mode = mode_override.unwrap_or(info.base.mode);
    let handle = os_mode.known_handle()?;
    let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;

    let reply = session.read_frame(
        Command::GetLightState,
        info.capabilities.light_state_len,
        0,
        handle,
    )?;
    let raw_slice = reply.data.get(..schema.byte_len()).ok_or_else(|| {
        Error::Protocol(format!(
            "GetLightState reply too short: {} bytes (expected {})",
            reply.data.len(),
            schema.byte_len()
        ))
    })?;
    let parsed = parse_light_state_for_schema(raw_slice, schema)?;

    let per_key_rgb = if info.capabilities.supports_per_key_rgb {
        let count = read_and_verify_light_count(session)?;
        let rgb_bytes = session.read_chunked(
            Command::GetKeyLightColor,
            0,
            PER_KEY_RGB_BYTES,
            handle,
            PER_KEY_RGB_CHUNK_LEN,
        )?;
        let colors = parse_per_key_rgb_table(&rgb_bytes)?;
        let non_black_count = colors.iter().filter(|&&rgb| rgb != [0, 0, 0]).count();
        let colors_hex = colors.into_iter().map(format_hex_rgb).collect();
        Some(PerKeyRgbView {
            led_count: count,
            non_black_count,
            colors_hex,
        })
    } else {
        None
    };

    Ok(build_lighting_view(
        &info.firmware.version,
        os_mode,
        handle,
        &parsed,
        raw_slice,
        per_key_rgb,
    ))
}

fn build_lighting_view(
    firmware_version: &str,
    os_mode: OsMode,
    profile_handle: u8,
    state: &LightState,
    raw_bytes: &[u8],
    per_key_rgb: Option<PerKeyRgbView>,
) -> LightingView {
    let main_info = find_main_effect_by_id(state.main.effect);
    let side_info = find_side_effect_by_id(state.side.effect);
    let shape = state.shape.map(|sh| ShapeLightingView {
        shape_id: sh.shape,
        shape_name: find_shape_by_id(sh.shape).map_or_else(
            || format!("Shape({})", sh.shape),
            |s| s.english_name.to_owned(),
        ),
        color: format_hex_rgb(sh.rgb),
        rgb: sh.rgb,
        speed: sh.ui_speed(),
        raw_speed: sh.raw_speed,
    });

    LightingView {
        firmware_version: firmware_version.to_owned(),
        os_mode,
        profile_handle,
        schema: state.schema,
        main: MainLightingView {
            effect_id: state.main.effect,
            effect_name: main_info.map_or_else(
                || format!("Unknown({})", state.main.effect),
                |e| e.english_name.to_owned(),
            ),
            enum_name: main_info.map_or_else(
                || format!("UNKNOWN_{}", state.main.effect),
                |e| e.enum_name.to_owned(),
            ),
            brightness: state.main.brightness,
            speed: state.main.ui_speed(),
            raw_speed: state.main.raw_speed,
            direction: state.main.direction,
            mode_flag: state.main.mode_flag,
            is_rgb: state.main.is_rgb(),
            palette: state.main.palette,
            color: format_hex_rgb(state.main.rgb),
            rgb: state.main.rgb,
        },
        side: SideLightingView {
            effect_id: state.side.effect,
            effect_name: side_info.map_or_else(
                || format!("Unknown({})", state.side.effect),
                |e| e.english_name.to_owned(),
            ),
            enum_name: side_info.map_or_else(
                || format!("UNKNOWN_{}", state.side.effect),
                |e| e.enum_name.to_owned(),
            ),
            brightness: state.side.brightness,
            speed: state.side.ui_speed(),
            raw_speed: state.side.raw_speed,
            mode_flag: state.side.mode_flag,
            is_rgb: state.side.is_rgb(),
            palette: state.side.palette,
            color: format_hex_rgb(state.side.rgb),
            rgb: state.side.rgb,
        },
        shape,
        per_key_rgb,
        raw_hex: crate::protocol::to_hex(raw_bytes),
    }
}

fn read_and_verify_light_count(session: &HidSession) -> Result<u8> {
    let reply = session.read_frame(Command::GetLightCount, 1, 0, 0)?;
    let count = reply
        .data
        .first()
        .copied()
        .ok_or_else(|| Error::Protocol("GetLightCount returned empty payload".to_owned()))?;
    if usize::from(count) != PER_KEY_LED_COUNT {
        return Err(Error::Protocol(format!(
            "unexpected GetLightCount {count} (expected {PER_KEY_LED_COUNT})"
        )));
    }
    Ok(count)
}

#[derive(Debug, Default, Clone)]
struct ResolvedMainPatch {
    effect: Option<u8>,
    brightness: Option<u8>,
    raw_speed: Option<u8>,
    direction: Option<u8>,
    mode_flag: Option<u8>,
    palette: Option<u8>,
    rgb: Option<[u8; 3]>,
}

#[derive(Debug, Default, Clone)]
struct ResolvedSidePatch {
    effect: Option<u8>,
    brightness: Option<u8>,
    raw_speed: Option<u8>,
    mode_flag: Option<u8>,
    palette: Option<u8>,
    rgb: Option<[u8; 3]>,
}

#[derive(Debug, Default, Clone)]
struct ResolvedShapePatch {
    shape: Option<u8>,
    rgb: Option<[u8; 3]>,
    raw_speed: Option<u8>,
}

#[derive(Debug, Clone)]
struct ResolvedLightingPatch {
    main: ResolvedMainPatch,
    side: ResolvedSidePatch,
    shape: Option<ResolvedShapePatch>,
}

fn resolve_main_effect(patch: &MainLightingPatch) -> Result<Option<u8>> {
    match (&patch.effect, patch.effect_id) {
        (Some(name), Some(id)) => {
            let found = find_main_effect(name).ok_or_else(|| {
                Error::Validation(format!("unknown main lighting effect '{name}'"))
            })?;
            if found.id != id {
                return Err(Error::Validation(format!(
                    "conflicting main effect '{name}' (id {}) and effect_id {id}",
                    found.id
                )));
            }
            Ok(Some(found.id))
        }
        (Some(name), None) => {
            let found = find_main_effect(name).ok_or_else(|| {
                Error::Validation(format!("unknown main lighting effect '{name}'"))
            })?;
            Ok(Some(found.id))
        }
        (None, Some(id)) => {
            let found = find_main_effect_by_id(id).ok_or_else(|| {
                Error::Validation(format!("unknown main lighting effect id {id}"))
            })?;
            Ok(Some(found.id))
        }
        (None, None) => Ok(None),
    }
}

fn resolve_side_effect(patch: &SideLightingPatch) -> Result<Option<u8>> {
    match (&patch.effect, patch.effect_id) {
        (Some(name), Some(id)) => {
            let found = find_side_effect(name).ok_or_else(|| {
                Error::Validation(format!("unknown side lighting effect '{name}'"))
            })?;
            if found.id != id {
                return Err(Error::Validation(format!(
                    "conflicting side effect '{name}' (id {}) and effect_id {id}",
                    found.id
                )));
            }
            Ok(Some(found.id))
        }
        (Some(name), None) => {
            let found = find_side_effect(name).ok_or_else(|| {
                Error::Validation(format!("unknown side lighting effect '{name}'"))
            })?;
            Ok(Some(found.id))
        }
        (None, Some(id)) => {
            let found = find_side_effect_by_id(id).ok_or_else(|| {
                Error::Validation(format!("unknown side lighting effect id {id}"))
            })?;
            Ok(Some(found.id))
        }
        (None, None) => Ok(None),
    }
}

fn resolve_shape_id(patch: &ShapeLightingPatch) -> Result<Option<u8>> {
    match (&patch.shape, patch.shape_id) {
        (Some(name), Some(id)) => {
            let found = find_shape(name)
                .ok_or_else(|| Error::Validation(format!("unknown decorative shape '{name}'")))?;
            if found.id != id {
                return Err(Error::Validation(format!(
                    "conflicting shape '{name}' (id {}) and shape_id {id}",
                    found.id
                )));
            }
            Ok(Some(found.id))
        }
        (Some(name), None) => {
            let found = find_shape(name)
                .ok_or_else(|| Error::Validation(format!("unknown decorative shape '{name}'")))?;
            Ok(Some(found.id))
        }
        (None, Some(id)) => Ok(Some(validate_shape_id(id)?)),
        (None, None) => Ok(None),
    }
}

fn resolve_raw_speed_pair(ui_speed: Option<u8>, raw_speed: Option<u8>) -> Result<Option<u8>> {
    match (ui_speed, raw_speed) {
        (Some(ui), Some(raw)) => {
            let expected_raw = ui_speed_to_raw(ui)?;
            let _ = raw_speed_to_ui(raw)?;
            if expected_raw != raw {
                return Err(Error::Validation(format!(
                    "conflicting speed (ui={ui} -> raw={expected_raw}) and raw_speed={raw}"
                )));
            }
            Ok(Some(raw))
        }
        (Some(ui), None) => Ok(Some(ui_speed_to_raw(ui)?)),
        (None, Some(raw)) => {
            let _ = raw_speed_to_ui(raw)?;
            Ok(Some(raw))
        }
        (None, None) => Ok(None),
    }
}

fn resolve_mode_flag_pair(mode_flag: Option<u8>, is_rgb: Option<bool>) -> Result<Option<u8>> {
    match (mode_flag, is_rgb) {
        (Some(flag), Some(rgb)) => {
            let valid = validate_mode_flag(flag)?;
            let expected = is_rgb_to_mode_flag(rgb);
            if valid != expected {
                return Err(Error::Validation(format!(
                    "conflicting mode_flag={valid} and is_rgb={rgb}"
                )));
            }
            Ok(Some(valid))
        }
        (Some(flag), None) => Ok(Some(validate_mode_flag(flag)?)),
        (None, Some(rgb)) => Ok(Some(is_rgb_to_mode_flag(rgb))),
        (None, None) => Ok(None),
    }
}

fn resolve_lighting_patch(patch: &LightingPatch) -> Result<ResolvedLightingPatch> {
    let main = match &patch.main {
        Some(m) => ResolvedMainPatch {
            effect: resolve_main_effect(m)?,
            brightness: m.brightness.map(validate_brightness).transpose()?,
            raw_speed: resolve_raw_speed_pair(m.speed, m.raw_speed)?,
            direction: m.direction.map(validate_direction).transpose()?,
            mode_flag: resolve_mode_flag_pair(m.mode_flag, m.is_rgb)?,
            palette: m.palette.map(validate_palette).transpose()?,
            rgb: m.color.as_deref().map(parse_hex_rgb).transpose()?,
        },
        None => ResolvedMainPatch::default(),
    };

    let side = match &patch.side {
        Some(s) => ResolvedSidePatch {
            effect: resolve_side_effect(s)?,
            brightness: s.brightness.map(validate_brightness).transpose()?,
            raw_speed: resolve_raw_speed_pair(s.speed, s.raw_speed)?,
            mode_flag: resolve_mode_flag_pair(s.mode_flag, s.is_rgb)?,
            palette: s.palette.map(validate_palette).transpose()?,
            rgb: s.color.as_deref().map(parse_hex_rgb).transpose()?,
        },
        None => ResolvedSidePatch::default(),
    };

    let shape = match &patch.shape {
        Some(sh) => Some(ResolvedShapePatch {
            shape: resolve_shape_id(sh)?,
            rgb: sh.color.as_deref().map(parse_hex_rgb).transpose()?,
            raw_speed: resolve_raw_speed_pair(sh.speed, sh.raw_speed)?,
        }),
        None => None,
    };

    Ok(ResolvedLightingPatch { main, side, shape })
}

/// Context captured when `main.brightness` is updated to `> 0` without explicitly specifying `main.color`.
#[derive(Debug, Clone, Copy)]
struct MainBrightnessScaleContext {
    old_brightness: u8,
    new_brightness: u8,
    old_rgb: [u8; 3],
}

struct LightWriteTarget {
    handle: u8,
    expected_bytes: Vec<u8>,
    segments: Vec<LightWriteSegment>,
    explicit_reserved_writes: Vec<u8>,
    main_brightness_scale: Option<MainBrightnessScaleContext>,
}

struct SetLightingOp {
    resolved: ResolvedLightingPatch,
    has_shape_patch: bool,
}

impl RmwOperation for SetLightingOp {
    type State = Vec<u8>;
    type Target = LightWriteTarget;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        let _ = info.base.mode.known_handle()?;
        let _ = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
        if self.has_shape_patch || self.resolved.main.effect == Some(EFFECT_ID_PRESET_SHAPE) {
            info.capabilities
                .require_decorative_lighting(&info.firmware)?;
        }
        if self.resolved.main.effect == Some(EFFECT_ID_SIGNAL_CUSTOM) {
            info.capabilities.require_per_key_rgb(&info.firmware)?;
        }
        Ok(())
    }

    fn read_current(&self, session: &HidSession, info: &DeviceSessionInfo) -> Result<Self::State> {
        let handle = info.base.mode.known_handle()?;
        let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
        let reply = session.read_frame(
            Command::GetLightState,
            info.capabilities.light_state_len,
            0,
            handle,
        )?;
        let slice = reply.data.get(..schema.byte_len()).ok_or_else(|| {
            Error::Protocol(format!(
                "GetLightState reply too short: {} bytes (expected {})",
                reply.data.len(),
                schema.byte_len()
            ))
        })?;
        Ok(slice.to_vec())
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current_bytes: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        let handle = info.base.mode.known_handle()?;
        let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
        let current_state = parse_light_state_for_schema(&current_bytes, schema)?;
        let next_state = apply_lighting_patch(&current_state, &self.resolved)?;
        let expected_bytes = encode_light_state(&next_state)?;
        let diff = compute_light_state_diff(&current_state, &next_state);
        let segments = diff_light_state_segments(&current_bytes, &expected_bytes)?;

        let mut explicit_reserved_writes = Vec::new();
        if self.resolved.main.palette.is_some()
            && info.capabilities.reserved_palette_indices.contains(&5)
        {
            explicit_reserved_writes.push(5);
        }
        if self.resolved.side.palette.is_some()
            && info.capabilities.reserved_palette_indices.contains(&13)
        {
            explicit_reserved_writes.push(13);
        }

        let main_brightness_scale = if self.resolved.main.rgb.is_none()
            && self.resolved.main.brightness.is_some()
            && next_state.main.brightness > 0
            && next_state.main.brightness != current_state.main.brightness
        {
            Some(MainBrightnessScaleContext {
                old_brightness: current_state.main.brightness,
                new_brightness: next_state.main.brightness,
                old_rgb: current_state.main.rgb,
            })
        } else {
            None
        };

        let snapshot = serde_json::to_value(build_lighting_view(
            &info.firmware.version,
            info.base.mode,
            handle,
            &current_state,
            &current_bytes,
            None,
        ))
        .map_err(|err| Error::Backup(format!("serialize lighting backup snapshot: {err}")))?;

        Ok(PreparedRmw {
            diff,
            backup_category: BackupCategory::Lighting,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current_bytes,
            backup_snapshot: snapshot,
            backup_note: Some("pre-set_lighting".to_owned()),
            target: LightWriteTarget {
                handle,
                expected_bytes,
                segments,
                explicit_reserved_writes,
                main_brightness_scale,
            },
        })
    }

    fn write(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        write_light_segments(session, target.handle, &target.segments)
    }

    fn verify(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let _ = verify_light_state_read_back(
            session,
            info,
            target.handle,
            &target.expected_bytes,
            &target.explicit_reserved_writes,
            target.main_brightness_scale,
        )?;
        Ok(())
    }

    fn verify_status(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<bool> {
        verify_light_state_read_back(
            session,
            info,
            target.handle,
            &target.expected_bytes,
            &target.explicit_reserved_writes,
            target.main_brightness_scale,
        )
    }
}

fn apply_lighting_patch(
    current: &LightState,
    resolved: &ResolvedLightingPatch,
) -> Result<LightState> {
    let mut next = current.clone();

    if let Some(effect) = resolved.main.effect {
        next.main.effect = effect;
    }
    if let Some(br) = resolved.main.brightness {
        next.main.brightness = br;
    }
    if let Some(spd) = resolved.main.raw_speed {
        next.main.raw_speed = spd;
    }
    if let Some(dir) = resolved.main.direction {
        next.main.direction = dir;
    }
    if let Some(flag) = resolved.main.mode_flag {
        next.main.mode_flag = flag;
    }
    if let Some(pal) = resolved.main.palette {
        next.main.palette = pal;
    }
    if let Some(rgb) = resolved.main.rgb {
        next.main.rgb = rgb;
    }

    let effect_is_no_rgb = find_main_effect_by_id(next.main.effect).is_some_and(|info| info.no_rgb);
    if effect_is_no_rgb {
        if resolved.main.mode_flag == Some(1) {
            return Err(Error::Validation(format!(
                "main effect {} locks mode_flag to 0 (custom RGB only; rainbow mode is unsupported)",
                next.main.effect
            )));
        }
        next.main.mode_flag = 0;
    }

    if let Some(effect) = resolved.side.effect {
        next.side.effect = effect;
    }
    if let Some(br) = resolved.side.brightness {
        next.side.brightness = br;
    }
    if let Some(spd) = resolved.side.raw_speed {
        next.side.raw_speed = spd;
    }
    if let Some(flag) = resolved.side.mode_flag {
        next.side.mode_flag = flag;
    }
    if let Some(pal) = resolved.side.palette {
        next.side.palette = pal;
    }
    if let Some(rgb) = resolved.side.rgb {
        next.side.rgb = rgb;
    }

    if let Some(sh_patch) = &resolved.shape {
        let mut shape = next.shape.ok_or_else(|| {
            Error::Validation("decorative shape patch requires 22-byte lighting schema".to_owned())
        })?;
        if let Some(id) = sh_patch.shape {
            shape.shape = id;
        }
        if let Some(rgb) = sh_patch.rgb {
            shape.rgb = rgb;
        }
        if let Some(spd) = sh_patch.raw_speed {
            shape.raw_speed = spd;
        }
        next.shape = Some(shape);
    }

    Ok(next)
}

fn compute_light_state_diff(before: &LightState, after: &LightState) -> Vec<FieldDiff> {
    let mut diff = Vec::new();
    push_diff_if_changed(
        &mut diff,
        "main.effect",
        before.main.effect,
        after.main.effect,
    );
    push_diff_if_changed(
        &mut diff,
        "main.brightness",
        before.main.brightness,
        after.main.brightness,
    );
    push_diff_if_changed(
        &mut diff,
        "main.speed",
        before.main.ui_speed(),
        after.main.ui_speed(),
    );
    push_diff_if_changed(
        &mut diff,
        "main.direction",
        before.main.direction,
        after.main.direction,
    );
    push_diff_if_changed(
        &mut diff,
        "main.mode_flag",
        before.main.mode_flag,
        after.main.mode_flag,
    );
    push_diff_if_changed(
        &mut diff,
        "main.palette",
        before.main.palette,
        after.main.palette,
    );
    if before.main.rgb != after.main.rgb {
        diff.push(FieldDiff::new(
            "main.color",
            format_hex_rgb(before.main.rgb),
            format_hex_rgb(after.main.rgb),
        ));
    }

    push_diff_if_changed(
        &mut diff,
        "side.effect",
        before.side.effect,
        after.side.effect,
    );
    push_diff_if_changed(
        &mut diff,
        "side.brightness",
        before.side.brightness,
        after.side.brightness,
    );
    push_diff_if_changed(
        &mut diff,
        "side.speed",
        before.side.ui_speed(),
        after.side.ui_speed(),
    );
    push_diff_if_changed(
        &mut diff,
        "side.mode_flag",
        before.side.mode_flag,
        after.side.mode_flag,
    );
    push_diff_if_changed(
        &mut diff,
        "side.palette",
        before.side.palette,
        after.side.palette,
    );
    if before.side.rgb != after.side.rgb {
        diff.push(FieldDiff::new(
            "side.color",
            format_hex_rgb(before.side.rgb),
            format_hex_rgb(after.side.rgb),
        ));
    }

    if let (Some(b_sh), Some(a_sh)) = (before.shape, after.shape) {
        compute_shape_diff(&mut diff, b_sh, a_sh);
    }

    diff
}

fn compute_shape_diff(diff: &mut Vec<FieldDiff>, before: ShapeLightState, after: ShapeLightState) {
    push_diff_if_changed(diff, "shape.id", before.shape, after.shape);
    if before.rgb != after.rgb {
        diff.push(FieldDiff::new(
            "shape.color",
            format_hex_rgb(before.rgb),
            format_hex_rgb(after.rgb),
        ));
    }
    push_diff_if_changed(diff, "shape.speed", before.ui_speed(), after.ui_speed());
}

fn push_diff_if_changed(diff: &mut Vec<FieldDiff>, field: &str, before: u8, after: u8) {
    if before != after {
        diff.push(FieldDiff::new(field, before.to_string(), after.to_string()));
    }
}

fn write_light_segments(
    session: &HidSession,
    handle: u8,
    segments: &[LightWriteSegment],
) -> Result<()> {
    for segment in segments {
        let _ = session.write_frame(
            Command::SetLightState,
            segment.offset,
            handle,
            &segment.data,
        )?;
    }
    Ok(())
}

const LIGHT_STATE_VERIFY_ATTEMPTS: usize = 6;
const LIGHT_STATE_VERIFY_POLL_DELAY: Duration = Duration::from_millis(20);
const PER_KEY_VERIFY_ATTEMPTS: usize = 3;
const PER_KEY_VERIFY_POLL_DELAY: Duration = Duration::from_millis(20);

fn main_rgb_matches_brightness_scale(
    idx: usize,
    actual_rgb: &[u8],
    expected_rgb: &[u8],
    scale: MainBrightnessScaleContext,
) -> bool {
    if scale.old_brightness == 0 {
        return false;
    }
    let channel = idx - 6;
    let (Some(&act), Some(&exp), Some(&old_raw)) = (
        actual_rgb.get(channel),
        expected_rgb.get(channel),
        scale.old_rgb.get(channel),
    ) else {
        return false;
    };
    if act == exp {
        return true;
    }
    let old_c = u32::from(old_raw);
    let old_br = u32::from(scale.old_brightness);
    let new_br = u32::from(scale.new_brightness);
    let scaled = (old_c * new_br / old_br).min(255);
    let tol = (100u32.div_ceil(old_br) * new_br / 100).max(4);
    let scaled_u8 = u8::try_from(scaled).unwrap_or(u8::MAX);
    let tol_u8 = u8::try_from(tol).unwrap_or(u8::MAX);
    act.abs_diff(scaled_u8) <= tol_u8
}

fn check_light_state_read_back(
    info: &DeviceSessionInfo,
    expected: &[u8],
    actual: &[u8],
    explicit_reserved_writes: &[u8],
    main_brightness_scale: Option<MainBrightnessScaleContext>,
) -> Result<bool> {
    let mut unverified_br0_rgb = false;
    for (idx, (&exp, &act)) in expected.iter().zip(actual.iter()).enumerate() {
        let idx_u8 = u8::try_from(idx).unwrap_or(u8::MAX);
        if info.capabilities.reserved_palette_indices.contains(&idx_u8)
            && !explicit_reserved_writes.contains(&idx_u8)
        {
            continue;
        }
        if exp == act {
            continue;
        }
        if (6..9).contains(&idx)
            && let Some(scale) = main_brightness_scale
        {
            if scale.old_brightness == 0 {
                if scale.old_rgb != [0, 0, 0] {
                    unverified_br0_rgb = true;
                    continue;
                }
            } else if let (Some(actual_rgb), Some(expected_rgb)) =
                (actual.get(6..9), expected.get(6..9))
                && main_rgb_matches_brightness_scale(idx, actual_rgb, expected_rgb, scale)
            {
                continue;
            }
        }
        return Err(Error::Protocol(format!(
            "lighting read-back mismatch at byte {idx}: expected 0x{exp:02x}, got 0x{act:02x}"
        )));
    }
    Ok(!unverified_br0_rgb)
}

fn verify_light_state_read_back(
    session: &HidSession,
    info: &DeviceSessionInfo,
    handle: u8,
    expected: &[u8],
    explicit_reserved_writes: &[u8],
    main_brightness_scale: Option<MainBrightnessScaleContext>,
) -> Result<bool> {
    let mut last_err = None;
    for attempt in 0..LIGHT_STATE_VERIFY_ATTEMPTS {
        if attempt > 0 {
            thread::sleep(LIGHT_STATE_VERIFY_POLL_DELAY);
        }
        let reply = session.read_frame(
            Command::GetLightState,
            info.capabilities.light_state_len,
            0,
            handle,
        )?;
        let actual = reply.data.get(..expected.len()).ok_or_else(|| {
            Error::Protocol(format!(
                "lighting read-back length mismatch: expected {} bytes, got {} bytes",
                expected.len(),
                reply.data.len()
            ))
        })?;
        match check_light_state_read_back(
            info,
            expected,
            actual,
            explicit_reserved_writes,
            main_brightness_scale,
        ) {
            Ok(verified) => return Ok(verified),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| Error::Protocol("lighting read-back failed".to_owned())))
}

/// Safely update main, side, and/or decorative lighting via the 8-step RMW pipeline (`0xD5`/`0xD6`).
pub fn set_lighting(
    session: &HidSession,
    store: &BackupStore,
    patch: &LightingPatch,
    dry_run: bool,
) -> Result<MutationResult> {
    let resolved = resolve_lighting_patch(patch)?;
    let op = SetLightingOp {
        resolved,
        has_shape_patch: patch.shape.is_some(),
    };
    execute_rmw(session, store, dry_run, &op)
}

fn resolve_per_key_target(target: &PerKeyTarget) -> Result<u8> {
    match target {
        PerKeyTarget::KeyName(name) => key_name_to_led(name),
        PerKeyTarget::MatrixIndex(idx) => {
            matrix_index_to_led(usize::from(*idx))?.ok_or_else(|| {
                Error::Validation(format!(
                    "matrix index {idx} has no addressable physical LED"
                ))
            })
        }
        PerKeyTarget::RowCol { row, col } => row_col_to_led(*row, *col)?.ok_or_else(|| {
            Error::Validation(format!(
                "matrix coordinate ({row}, {col}) is an unused gap with no physical LED"
            ))
        }),
        PerKeyTarget::SideLed(side_idx) => side_led_to_led(*side_idx),
        PerKeyTarget::LedIndex(led_idx) => {
            if usize::from(*led_idx) >= PER_KEY_LED_COUNT {
                return Err(Error::Validation(format!(
                    "LED index {led_idx} out of range (expected 0..={})",
                    PER_KEY_LED_COUNT - 1
                )));
            }
            Ok(*led_idx)
        }
    }
}

fn resolve_per_key_updates(updates: &[PerKeyColorSpec]) -> Result<BTreeMap<u8, [u8; 3]>> {
    let mut map = BTreeMap::new();
    for spec in updates {
        let led_idx = resolve_per_key_target(&spec.target)?;
        let rgb = parse_hex_rgb(&spec.color)?;
        if let Some(prev) = map.insert(led_idx, rgb)
            && prev != rgb
        {
            return Err(Error::Validation(format!(
                "conflicting colors specified for LED {led_idx}: {} vs {}",
                format_hex_rgb(prev),
                format_hex_rgb(rgb)
            )));
        }
    }
    Ok(map)
}

struct PerKeyWriteTarget {
    handle: u8,
    expected_bytes: Vec<u8>,
    changed_tuples: Vec<(u8, [u8; 3])>,
}

struct SetPerKeyRgbOp {
    resolved_updates: BTreeMap<u8, [u8; 3]>,
    clear_others: Option<[u8; 3]>,
}

const PER_KEY_MAIN_KEY_LED_COUNT: usize = 84;
const SIDE_EFFECT_STATIC_ID: u8 = 2;

fn per_key_led_matches_scaled(expected: [u8; 3], actual: [u8; 3], brightness: u8) -> bool {
    if expected == actual {
        return true;
    }
    if expected == [0, 0, 0] || brightness == 0 {
        return false;
    }

    let br = u32::from(brightness);
    let [er, eg, eb] = expected;
    let [ar, ag, ab] = actual;
    let mut max_scaled = 0u32;

    for (exp_c, act_c) in [(er, ar), (eg, ag), (eb, ab)] {
        if exp_c == 0 {
            if act_c != 0 {
                return false;
            }
            continue;
        }
        if act_c > exp_c {
            return false;
        }
        let exp_u = u32::from(exp_c);
        let act_u = u32::from(act_c);
        let scaled = (exp_u * br * 200) / 25_500;
        let uncapped = (exp_u * br) / 100;
        max_scaled = max_scaled.max(scaled);

        if act_u > uncapped + 3 {
            return false;
        }
        if scaled >= 8 {
            let min_act = ((scaled * 3) / 4).saturating_sub(2).max(1);
            if act_u < min_act {
                return false;
            }
        }
    }

    if actual == [0, 0, 0] && max_scaled >= 4 {
        return false;
    }

    for ((left_exp, left_act), (right_exp, right_act)) in [
        ((er, ar), (eg, ag)),
        ((er, ar), (eb, ab)),
        ((eg, ag), (eb, ab)),
    ] {
        if left_exp > 0 && right_exp > 0 {
            let exp_a = u32::from(left_exp);
            let exp_b = u32::from(right_exp);
            let act_a = u32::from(left_act);
            let act_b = u32::from(right_act);
            let diff = (act_a * exp_b).abs_diff(act_b * exp_a);
            let tol = 2 * (exp_a + exp_b);
            if diff > tol {
                return false;
            }
        }
    }

    true
}

fn check_per_key_read_back_for_state(
    actual_bytes: &[u8],
    expected_bytes: &[u8],
    changed_tuples: &[(u8, [u8; 3])],
    light_state: &LightState,
) -> Result<bool> {
    if actual_bytes == expected_bytes {
        return Ok(true);
    }
    if light_state.main.effect != EFFECT_ID_SIGNAL_CUSTOM || light_state.main.brightness == 0 {
        return Ok(false);
    }
    let actual_table = parse_per_key_rgb_table(actual_bytes)?;
    let side_static =
        light_state.side.effect == SIDE_EFFECT_STATIC_ID && light_state.side.brightness > 0;
    let mut side_unverified = false;
    for &(led_idx, expected_rgb) in changed_tuples {
        let idx_usize = usize::from(led_idx);
        let actual_rgb = actual_table.get(idx_usize).copied().ok_or_else(|| {
            Error::Protocol(format!(
                "per_key_rgb read-back missing LED {led_idx} in {} entries",
                actual_table.len()
            ))
        })?;
        if idx_usize >= PER_KEY_MAIN_KEY_LED_COUNT && !side_static {
            if actual_rgb != expected_rgb {
                side_unverified = true;
            }
            continue;
        }
        let channel_brightness = if idx_usize >= PER_KEY_MAIN_KEY_LED_COUNT {
            light_state.side.brightness
        } else {
            light_state.main.brightness
        };
        if !per_key_led_matches_scaled(expected_rgb, actual_rgb, channel_brightness) {
            return Err(Error::Protocol(format!(
                "per_key_rgb read-back mismatch at LED {led_idx}: expected {}, got {}",
                format_hex_rgb(expected_rgb),
                format_hex_rgb(actual_rgb)
            )));
        }
    }
    Ok(!side_unverified)
}

fn verify_per_key_rgb_read_back(
    session: &HidSession,
    info: &DeviceSessionInfo,
    handle: u8,
    expected_bytes: &[u8],
    changed_tuples: &[(u8, [u8; 3])],
) -> Result<bool> {
    let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
    let state_reply = session.read_frame(
        Command::GetLightState,
        info.capabilities.light_state_len,
        0,
        handle,
    )?;
    let state_slice = state_reply.data.get(..schema.byte_len()).ok_or_else(|| {
        Error::Protocol(format!(
            "GetLightState reply too short: {} bytes (expected {})",
            state_reply.data.len(),
            schema.byte_len()
        ))
    })?;
    let light_state = parse_light_state_for_schema(state_slice, schema)?;

    let mut last_err = None;
    for attempt in 0..PER_KEY_VERIFY_ATTEMPTS {
        if attempt > 0 {
            thread::sleep(PER_KEY_VERIFY_POLL_DELAY);
        }
        let actual = session.read_chunked(
            Command::GetKeyLightColor,
            0,
            PER_KEY_RGB_BYTES,
            handle,
            PER_KEY_RGB_CHUNK_LEN,
        )?;
        if actual.len() != expected_bytes.len() {
            return Err(Error::Protocol(format!(
                "per_key_rgb read-back length mismatch: expected {} bytes, got {} bytes",
                expected_bytes.len(),
                actual.len()
            )));
        }
        match check_per_key_read_back_for_state(
            &actual,
            expected_bytes,
            changed_tuples,
            &light_state,
        ) {
            Ok(verified) => return Ok(verified),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| Error::Protocol("per_key_rgb read-back failed".to_owned())))
}

impl RmwOperation for SetPerKeyRgbOp {
    type State = Vec<u8>;
    type Target = PerKeyWriteTarget;

    fn check_capabilities(&self, info: &DeviceSessionInfo) -> Result<()> {
        let _ = info.base.mode.known_handle()?;
        info.capabilities.require_per_key_rgb(&info.firmware)
    }

    fn read_current(&self, session: &HidSession, info: &DeviceSessionInfo) -> Result<Self::State> {
        let handle = info.base.mode.known_handle()?;
        let _ = read_and_verify_light_count(session)?;
        let raw = session.read_chunked(
            Command::GetKeyLightColor,
            0,
            PER_KEY_RGB_BYTES,
            handle,
            PER_KEY_RGB_CHUNK_LEN,
        )?;
        if raw.len() != PER_KEY_RGB_BYTES {
            return Err(Error::Protocol(format!(
                "GetKeyLightColor returned {} bytes (expected {PER_KEY_RGB_BYTES})",
                raw.len()
            )));
        }
        Ok(raw)
    }

    fn prepare(
        &self,
        info: &DeviceSessionInfo,
        current_bytes: Self::State,
    ) -> Result<PreparedRmw<Self::Target>> {
        let handle = info.base.mode.known_handle()?;
        let current_table = parse_per_key_rgb_table(&current_bytes)?;
        let mut next_table = self
            .clear_others
            .map_or_else(|| current_table.clone(), |bg| vec![bg; PER_KEY_LED_COUNT]);

        for (&led_idx, &rgb) in &self.resolved_updates {
            if let Some(slot) = next_table.get_mut(usize::from(led_idx)) {
                *slot = rgb;
            }
        }

        let expected_bytes = encode_per_key_rgb_table(&next_table)?;
        let (diff, changed_tuples) = diff_per_key_tables(&current_table, &next_table)?;
        let side_leds_modified = self.clear_others.is_some()
            || self
                .resolved_updates
                .keys()
                .any(|&idx| usize::from(idx) >= PER_KEY_MAIN_KEY_LED_COUNT);

        let current_hex: Vec<String> = current_table.iter().copied().map(format_hex_rgb).collect();
        let snapshot = serde_json::json!({
            "os_mode": info.base.mode,
            "led_count": PER_KEY_LED_COUNT,
            "side_leds_modified": side_leds_modified,
            "colors_hex": current_hex,
        });

        Ok(PreparedRmw {
            diff,
            backup_category: BackupCategory::PerKeyRgb,
            backup_os_mode: info.base.mode,
            backup_raw_bytes: current_bytes,
            backup_snapshot: snapshot,
            backup_note: Some("pre-set_per_key_rgb".to_owned()),
            target: PerKeyWriteTarget {
                handle,
                expected_bytes,
                changed_tuples,
            },
        })
    }

    fn write(
        &self,
        session: &HidSession,
        _info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let batches = encode_signal_color_batches(&target.changed_tuples)?;
        let batch_refs: Vec<&[u8]> = batches.iter().map(Vec::as_slice).collect();
        session.write_frames_fixed_addr(Command::SetSignalColor, 0, target.handle, &batch_refs)
    }

    fn verify(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<()> {
        let _ = verify_per_key_rgb_read_back(
            session,
            info,
            target.handle,
            &target.expected_bytes,
            &target.changed_tuples,
        )?;
        Ok(())
    }

    fn verify_status(
        &self,
        session: &HidSession,
        info: &DeviceSessionInfo,
        target: &Self::Target,
    ) -> Result<bool> {
        verify_per_key_rgb_read_back(
            session,
            info,
            target.handle,
            &target.expected_bytes,
            &target.changed_tuples,
        )
    }
}

type PerKeyDiffResult = (Vec<FieldDiff>, Vec<(u8, [u8; 3])>);

fn diff_per_key_tables(before: &[[u8; 3]], after: &[[u8; 3]]) -> Result<PerKeyDiffResult> {
    let mut diff = Vec::new();
    let mut changed = Vec::new();
    for (idx, (&b_rgb, &a_rgb)) in before.iter().zip(after.iter()).enumerate() {
        if b_rgb != a_rgb {
            let led_idx = u8::try_from(idx)
                .map_err(|_| Error::Validation(format!("LED index {idx} exceeds u8")))?;
            diff.push(FieldDiff::new(
                format!("per_key_rgb.led_{led_idx}"),
                format_hex_rgb(b_rgb),
                format_hex_rgb(a_rgb),
            ));
            changed.push((led_idx, a_rgb));
        }
    }
    Ok((diff, changed))
}

/// Safely paint individual per-key / side LEDs (`0xD1`/`0xD2`/`0xD8`), gated by firmware capability.
pub fn set_per_key_rgb(
    session: &HidSession,
    store: &BackupStore,
    updates: &[PerKeyColorSpec],
    clear_others: Option<[u8; 3]>,
    dry_run: bool,
) -> Result<MutationResult> {
    let resolved_updates = resolve_per_key_updates(updates)?;
    let op = SetPerKeyRgbOp {
        resolved_updates,
        clear_others,
    };
    execute_rmw(session, store, dry_run, &op)
}

/// Restore a `BackupCategory::Lighting` backup record (called under `HidSession::with_rmw_lock`).
///
/// Restores cleanly without creating a redundant backup in `BackupStore` and returns the restored
/// `backup_id` on [`MutationResult`], matching all other domain restore handlers.
pub fn restore_lighting_from_backup(
    session: &HidSession,
    _store: &BackupStore,
    info: &DeviceSessionInfo,
    record: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    if record.metadata.category != BackupCategory::Lighting {
        return Err(Error::Backup(format!(
            "expected Lighting backup category, got {:?}",
            record.metadata.category
        )));
    }
    if record.metadata.firmware_version != info.firmware.version {
        return Err(Error::Firmware {
            firmware: info.firmware.version.clone(),
            reason: format!(
                "backup {} targets firmware {}, refusing cross-firmware restore",
                record.metadata.backup_id, record.metadata.firmware_version
            ),
        });
    }
    if record.metadata.os_mode != info.base.mode {
        return Err(Error::Backup(format!(
            "backup {} targets OS mode {:?}, current device mode is {:?}",
            record.metadata.backup_id, record.metadata.os_mode, info.base.mode
        )));
    }
    let handle = info.base.mode.known_handle()?;
    let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
    if record.raw_bytes.len() != schema.byte_len() {
        return Err(Error::Backup(format!(
            "lighting backup {} has {} bytes (expected {} for {:?})",
            record.metadata.backup_id,
            record.raw_bytes.len(),
            schema.byte_len(),
            schema
        )));
    }

    let _ = parse_light_state_for_schema(&record.raw_bytes, schema)?;
    let current_reply = session.read_frame(
        Command::GetLightState,
        info.capabilities.light_state_len,
        0,
        handle,
    )?;
    let current_bytes = current_reply
        .data
        .get(..schema.byte_len())
        .ok_or_else(|| {
            Error::Protocol(format!(
                "GetLightState reply too short: {} bytes (expected {})",
                current_reply.data.len(),
                schema.byte_len()
            ))
        })?
        .to_vec();
    let mut target_bytes = record.raw_bytes.clone();
    for &idx in info.capabilities.reserved_palette_indices {
        let idx_usize = usize::from(idx);
        if let (Some(dst), Some(&src)) = (
            target_bytes.get_mut(idx_usize),
            current_bytes.get(idx_usize),
        ) {
            *dst = src;
        }
    }
    let current_state = parse_light_state_for_schema(&current_bytes, schema)?;
    let target_state = parse_light_state_for_schema(&target_bytes, schema)?;
    let diff = compute_light_state_diff(&current_state, &target_state);
    if diff.is_empty() {
        return Ok(MutationResult::unchanged());
    }
    if dry_run {
        return Ok(MutationResult::dry_run(diff));
    }

    let segments = diff_light_state_segments(&current_bytes, &target_bytes)?;
    write_light_segments(session, handle, &segments)?;
    let verified = verify_light_state_read_back(session, info, handle, &target_bytes, &[], None)?;

    Ok(MutationResult::applied(
        Some(record.metadata.backup_id.clone()),
        diff,
        verified,
    ))
}

/// Restore a `BackupCategory::PerKeyRgb` backup record (called under `HidSession::with_rmw_lock`).
///
/// Restores cleanly without creating a redundant backup in `BackupStore` and returns the restored
/// `backup_id` on [`MutationResult`], matching all other domain restore handlers.
pub fn restore_per_key_rgb_from_backup(
    session: &HidSession,
    _store: &BackupStore,
    info: &DeviceSessionInfo,
    record: &BackupRecord,
    dry_run: bool,
) -> Result<MutationResult> {
    if record.metadata.category != BackupCategory::PerKeyRgb {
        return Err(Error::Backup(format!(
            "expected PerKeyRgb backup category, got {:?}",
            record.metadata.category
        )));
    }
    if record.metadata.firmware_version != info.firmware.version {
        return Err(Error::Firmware {
            firmware: info.firmware.version.clone(),
            reason: format!(
                "backup {} targets firmware {}, refusing cross-firmware restore",
                record.metadata.backup_id, record.metadata.firmware_version
            ),
        });
    }
    if record.metadata.os_mode != info.base.mode {
        return Err(Error::Backup(format!(
            "backup {} targets OS mode {:?}, current device mode is {:?}",
            record.metadata.backup_id, record.metadata.os_mode, info.base.mode
        )));
    }
    info.capabilities.require_per_key_rgb(&info.firmware)?;
    let handle = info.base.mode.known_handle()?;
    let mut target_table = parse_per_key_rgb_table(&record.raw_bytes)?;

    let _ = read_and_verify_light_count(session)?;
    let current_bytes = session.read_chunked(
        Command::GetKeyLightColor,
        0,
        PER_KEY_RGB_BYTES,
        handle,
        PER_KEY_RGB_CHUNK_LEN,
    )?;
    let current_table = parse_per_key_rgb_table(&current_bytes)?;

    let side_leds_modified = record
        .snapshot
        .get("side_leds_modified")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    if !side_leds_modified {
        let schema = LightSchema::from_byte_len(info.capabilities.light_state_len)?;
        let state_reply = session.read_frame(
            Command::GetLightState,
            info.capabilities.light_state_len,
            0,
            handle,
        )?;
        let state_slice = state_reply.data.get(..schema.byte_len()).ok_or_else(|| {
            Error::Protocol(format!(
                "GetLightState reply too short: {} bytes (expected {})",
                state_reply.data.len(),
                schema.byte_len()
            ))
        })?;
        let light_state = parse_light_state_for_schema(state_slice, schema)?;
        if light_state.side.effect != SIDE_EFFECT_STATIC_ID || light_state.side.brightness == 0 {
            for idx in PER_KEY_MAIN_KEY_LED_COUNT..PER_KEY_LED_COUNT {
                if let (Some(dst), Some(&src)) = (target_table.get_mut(idx), current_table.get(idx))
                {
                    *dst = src;
                }
            }
        }
    }

    let expected_bytes = encode_per_key_rgb_table(&target_table)?;
    let (diff, changed_tuples) = diff_per_key_tables(&current_table, &target_table)?;
    if diff.is_empty() {
        return Ok(MutationResult::unchanged());
    }
    if dry_run {
        return Ok(MutationResult::dry_run(diff));
    }

    let batches = encode_signal_color_batches(&changed_tuples)?;
    let batch_refs: Vec<&[u8]> = batches.iter().map(Vec::as_slice).collect();
    session.write_frames_fixed_addr(Command::SetSignalColor, 0, handle, &batch_refs)?;

    let verified =
        verify_per_key_rgb_read_back(session, info, handle, &expected_bytes, &changed_tuples)?;

    Ok(MutationResult::applied(
        Some(record.metadata.backup_id.clone()),
        diff,
        verified,
    ))
}

/// Restore a specific lighting/per-key backup or the latest matching one for current firmware/OS mode.
pub fn restore_lighting(
    session: &HidSession,
    store: &BackupStore,
    backup_id: Option<&str>,
    dry_run: bool,
) -> Result<MutationResult> {
    session.with_rmw_lock(|| {
        let info = session.refresh_device_info()?;
        let _ = info.base.mode.known_handle()?;

        let target_id = if let Some(id) = backup_id {
            id.to_owned()
        } else {
            let entries = store.list()?;
            entries
                .into_iter()
                .find(|entry| {
                    matches!(
                        entry.category,
                        BackupCategory::Lighting | BackupCategory::PerKeyRgb
                    ) && entry.firmware_version == info.firmware.version
                        && entry.os_mode == info.base.mode
                })
                .map(|entry| entry.backup_id)
                .ok_or_else(|| {
                    Error::Backup(format!(
                        "no lighting or per_key_rgb backup found for firmware {} and OS mode {:?}",
                        info.firmware.version, info.base.mode
                    ))
                })?
        };

        let record = store.load_for_restore(&target_id, &info.firmware, info.base.mode)?;
        match record.metadata.category {
            BackupCategory::Lighting => {
                restore_lighting_from_backup(session, store, &info, &record, dry_run)
            }
            BackupCategory::PerKeyRgb => {
                restore_per_key_rgb_from_backup(session, store, &info, &record, dry_run)
            }
            other => Err(Error::Backup(format!(
                "backup {target_id} has category {other:?}, expected Lighting or PerKeyRgb"
            ))),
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

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_domain_lighting")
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

    struct ReservedSlotMutatingTransport {
        inner: MockTransport,
        override_slot_5: Option<u8>,
        override_slot_13: Option<u8>,
        corrupt_byte_10: bool,
    }

    impl Transport for ReservedSlotMutatingTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::GetLightState.as_u8() {
                let key = self.inner.active_session_key();
                if let (Some(v5), Some(slot)) = (self.override_slot_5, rep.get_mut(8 + 5)) {
                    *slot = v5 ^ key;
                }
                if let (Some(v13), Some(slot)) = (self.override_slot_13, rep.get_mut(8 + 13)) {
                    *slot = v13 ^ key;
                }
                if self.corrupt_byte_10
                    && let Some(slot) = rep.get_mut(8 + 10)
                {
                    *slot ^= 0x01;
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn get_and_set_lighting_on_fw_2_0_0_7_handles_side_shape_dry_run_and_restore() -> Result<()> {
        let temp = TempDirGuard::new("fw2007_lighting")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let initial = get_lighting(&session, None)?;
        assert_eq!(initial.schema, LightSchema::Extended22);
        assert_eq!(initial.main.effect_id, 17);
        assert_eq!(initial.main.color, "#400035");
        assert_eq!(initial.side.color, "#6f0033");
        assert_eq!(
            initial.shape.as_ref().map(|s| s.color.as_str()),
            Some("#ff0000")
        );
        assert_eq!(initial.per_key_rgb.as_ref().map(|p| p.led_count), Some(104));

        // dry_run does not write or create backups.
        let patch = LightingPatch {
            side: Some(SideLightingPatch {
                effect: Some("Static".to_owned()),
                brightness: Some(20),
                color: Some("#0044ff".to_owned()),
                ..SideLightingPatch::default()
            }),
            shape: Some(ShapeLightingPatch {
                shape: Some("Butterfly".to_owned()),
                color: Some("#112233".to_owned()),
                speed: Some(4),
                ..ShapeLightingPatch::default()
            }),
            ..LightingPatch::default()
        };
        let dry = set_lighting(&session, &store, &patch, true)?;
        assert!(!dry.applied);
        assert!(!dry.verified);
        assert!(dry.backup_id.is_none());
        assert!(!dry.diff.is_empty());
        assert!(store.list()?.is_empty());

        let applied = set_lighting(&session, &store, &patch, false)?;
        assert!(applied.applied);
        assert!(applied.verified);
        let backup_id = applied
            .backup_id
            .ok_or_else(|| Error::Backup("expected backup_id".to_owned()))?;

        // Verify untouched main channel preserved & side/shape updated.
        let after = get_lighting(&session, None)?;
        assert_eq!(after.main, initial.main);
        assert_eq!(after.side.effect_id, 2);
        assert_eq!(after.side.brightness, 20);
        assert_eq!(after.side.color, "#0044ff");
        assert_eq!(after.shape.as_ref().map(|s| s.shape_id), Some(3));
        assert_eq!(
            after.shape.as_ref().map(|s| s.color.as_str()),
            Some("#112233")
        );
        assert_eq!(after.shape.as_ref().map(|s| s.raw_speed), Some(0));

        // Unchanged patch is a no-op.
        let unchanged = set_lighting(&session, &store, &patch, false)?;
        assert_eq!(unchanged, MutationResult::unchanged());

        // Restore using restore_lighting(None) -> finds latest matching backup (initial state)
        // without creating any redundant backup entry.
        let backup_count_before = store.list()?.len();
        let restored = restore_lighting(&session, &store, None, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert_eq!(restored.backup_id.as_deref(), Some(backup_id.as_str()));
        assert_eq!(store.list()?.len(), backup_count_before);
        let final_view = get_lighting(&session, None)?;
        assert_eq!(final_view, initial);

        // Restoring again is an idempotent no-op.
        assert_eq!(
            restore_lighting(&session, &store, Some(&backup_id), false)?,
            MutationResult::unchanged()
        );
        assert_eq!(get_lighting(&session, None)?, initial);
        Ok(())
    }

    #[test]
    fn windows_os_mode_routing_targets_handle_1_without_touching_mac() -> Result<()> {
        let temp = TempDirGuard::new("win_routing")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(
            MockTransport::fw_2_0_0_7().with_os_mode(OsMode::Windows),
        ));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        let mac_before = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?
            .light_state(0)
            .unwrap_or(&[])
            .to_vec();

        let win_view = get_lighting(&session, None)?;
        assert_eq!(win_view.os_mode, OsMode::Windows);
        assert_eq!(win_view.profile_handle, 1);
        assert_eq!(win_view.main.effect_id, 6);
        assert_eq!(win_view.side.effect_id, 4);

        let patch = LightingPatch {
            main: Some(MainLightingPatch {
                effect: Some("Gaming".to_owned()),
                brightness: Some(80),
                color: Some("#12ab34".to_owned()),
                ..MainLightingPatch::default()
            }),
            ..LightingPatch::default()
        };
        let res = set_lighting(&session, &store, &patch, false)?;
        assert!(res.applied);
        assert!(res.verified);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("mutex poisoned".to_owned()))?;
        assert_eq!(guard.light_state(0), Some(mac_before.as_slice()));
        let win_state = guard.light_state(1).unwrap_or(&[]);
        assert_eq!(win_state.first().copied(), Some(17));
        assert_eq!(win_state.get(1).copied(), Some(80));
        assert_eq!(win_state.get(4).copied(), Some(0)); // noRGB locked to 0
        drop(guard);
        Ok(())
    }

    #[test]
    fn fw_1_0_16_6_preserves_reserved_palettes_and_gates_shape_but_allows_per_key() -> Result<()> {
        let temp = TempDirGuard::new("fw10166")?;
        let store = BackupStore::new(temp.path());
        let transport = ReservedSlotMutatingTransport {
            inner: MockTransport::fw_1_0_16_6(),
            override_slot_5: Some(0x77),
            override_slot_13: Some(0x88),
            corrupt_byte_10: false,
        };
        let session = HidSession::from_transport(transport);

        // 22-byte shape patch and effect 22 fail closed with Error::Firmware.
        let shape_err = set_lighting(
            &session,
            &store,
            &LightingPatch {
                shape: Some(ShapeLightingPatch {
                    shape: Some("Heart".to_owned()),
                    ..ShapeLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(shape_err, Err(Error::Firmware { .. })));

        let fx22_err = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(22),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(fx22_err, Err(Error::Firmware { .. })));

        // Non-shape lighting succeeds even when reserved slots 5 & 13 return firmware values.
        let ok = set_lighting(
            &session,
            &store,
            &LightingPatch {
                side: Some(SideLightingPatch {
                    brightness: Some(55),
                    ..SideLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        assert!(ok.applied);
        assert!(ok.verified);

        // Effect 21 (SIGNAL_CUSTOM_MODE) and per-key RGB are supported on 1.0.16.6.
        let fx21_ok = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(21),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        assert!(fx21_ok.applied);

        let pk_ok = set_per_key_rgb(
            &session,
            &store,
            &[PerKeyColorSpec::key("ESC", "#ff00aa")],
            None,
            false,
        )?;
        assert!(pk_ok.applied);
        assert!(pk_ok.verified);
        Ok(())
    }

    #[test]
    fn fw_1_0_16_6_still_fails_closed_when_non_reserved_byte_mismatches() -> Result<()> {
        let temp = TempDirGuard::new("fw10166_bad_verify")?;
        let store = BackupStore::new(temp.path());
        let transport = ReservedSlotMutatingTransport {
            inner: MockTransport::fw_1_0_16_6(),
            override_slot_5: Some(0x77),
            override_slot_13: Some(0x88),
            corrupt_byte_10: true,
        };
        let session = HidSession::from_transport(transport);
        let res = set_lighting(
            &session,
            &store,
            &LightingPatch {
                side: Some(SideLightingPatch {
                    brightness: Some(55),
                    ..SideLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(res, Err(Error::Protocol(_))));
        Ok(())
    }

    #[test]
    fn no_rgb_effects_reject_explicit_rainbow_mode_and_lock_mode_flag_to_zero() -> Result<()> {
        let temp = TempDirGuard::new("no_rgb_lock")?;
        let store = BackupStore::new(temp.path());
        let session =
            HidSession::from_transport(MockTransport::fw_2_0_0_7().with_os_mode(OsMode::Windows));

        let err = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect: Some("Identify".to_owned()),
                    is_rgb: Some(true),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(err, Err(Error::Validation(_))));

        // Windows profile starts with mode_flag = 1; switching to Windmill (19) locks mode_flag = 0.
        let res = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(19),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        assert!(res.applied);
        assert!(res.verified);
        let view = get_lighting(&session, None)?;
        assert_eq!(view.main.effect_id, 19);
        assert_eq!(view.main.mode_flag, 0);
        assert!(!view.main.is_rgb);
        Ok(())
    }

    #[test]
    fn fw_1_0_14_6_rejects_per_key_rgb_effect_21_and_shape_22() -> Result<()> {
        let temp = TempDirGuard::new("fw10146")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_1_0_14_6());

        let view = get_lighting(&session, None)?;
        assert_eq!(view.schema, LightSchema::Legacy17);
        assert!(view.shape.is_none());
        assert!(view.per_key_rgb.is_none());

        let fx21_err = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect: Some("Custom".to_owned()),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(fx21_err, Err(Error::Firmware { .. })));

        let pk_err = set_per_key_rgb(
            &session,
            &store,
            &[PerKeyColorSpec::key("ESC", "#ff0000")],
            None,
            false,
        );
        assert!(matches!(pk_err, Err(Error::Firmware { .. })));
        assert!(store.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn per_key_rgb_batching_knob_mapping_validation_and_restore_work() -> Result<()> {
        let temp = TempDirGuard::new("per_key_rgb")?;
        let store = BackupStore::new(temp.path());
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMock(Arc::clone(&mock)));

        // KNOB_CW and unknown key fail closed with Error::Validation.
        assert!(matches!(
            set_per_key_rgb(
                &session,
                &store,
                &[PerKeyColorSpec::key("KNOB_CW", "#112233")],
                None,
                false
            ),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            set_per_key_rgb(
                &session,
                &store,
                &[PerKeyColorSpec::key("UNKNOWN_KEY", "#112233")],
                None,
                false
            ),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            set_per_key_rgb(
                &session,
                &store,
                &[
                    PerKeyColorSpec::key("KNOB_PRESS", "#111111"),
                    PerKeyColorSpec::key("KNOB_CCW", "#222222"),
                ],
                None,
                false
            ),
            Err(Error::Validation(_))
        ));

        // Batch > 14 LEDs + KNOB_PRESS (led 83) + SIDE_0 (led 84) + clear_others.
        let mut specs: Vec<PerKeyColorSpec> = (1..16u8)
            .map(|i| PerKeyColorSpec::led_index(i, "#00ff88"))
            .collect();
        specs.push(PerKeyColorSpec::key("KNOB_PRESS", "#ff0000"));
        specs.push(PerKeyColorSpec::side_led(0, "#0000ff"));
        specs.push(PerKeyColorSpec::row_col(0, 0, "#ffffff"));

        // dry_run leaves mock untouched.
        let dry = set_per_key_rgb(&session, &store, &specs, Some([0x10, 0x10, 0x10]), true)?;
        assert!(!dry.applied);
        assert!(dry.backup_id.is_none());
        assert_eq!(dry.diff.len(), 104);

        let applied = set_per_key_rgb(&session, &store, &specs, Some([0x10, 0x10, 0x10]), false)?;
        assert!(applied.applied);
        assert!(applied.verified);
        let backup_id = applied
            .backup_id
            .ok_or_else(|| Error::Backup("expected backup_id".to_owned()))?;

        let view = get_lighting(&session, None)?;
        let pk = view
            .per_key_rgb
            .ok_or_else(|| Error::Protocol("missing per_key_rgb".to_owned()))?;
        assert_eq!(pk.colors_hex.first().map(String::as_str), Some("#ffffff"));
        assert_eq!(pk.colors_hex.get(1).map(String::as_str), Some("#00ff88"));
        assert_eq!(pk.colors_hex.get(83).map(String::as_str), Some("#ff0000"));
        assert_eq!(pk.colors_hex.get(84).map(String::as_str), Some("#0000ff"));
        assert_eq!(pk.colors_hex.get(103).map(String::as_str), Some("#101010"));

        // dry_run restore leaves painted state intact and creates no backups.
        let count_before = store.list()?.len();
        let dry_restore = restore_lighting(&session, &store, Some(&backup_id), true)?;
        assert!(!dry_restore.applied);
        assert!(dry_restore.backup_id.is_none());
        assert_eq!(dry_restore.diff.len(), 104);
        assert_eq!(store.list()?.len(), count_before);

        // Restore pre-paint black state via restore_lighting(None) without creating an extra backup.
        let restored = restore_lighting(&session, &store, None, false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert_eq!(restored.backup_id.as_deref(), Some(backup_id.as_str()));
        assert_eq!(store.list()?.len(), count_before);
        let view_after = get_lighting(&session, None)?;
        assert_eq!(view_after.per_key_rgb.map(|p| p.non_black_count), Some(0));

        // Direct restore_*_from_backup helpers reject mismatched BackupCategory.
        let info = session.refresh_device_info()?;
        let loaded = store.load(&backup_id)?;
        assert!(matches!(
            restore_lighting_from_backup(&session, &store, &info, &loaded, false),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    struct ReservedRestoreSimState {
        inner: MockTransport,
        reserved_5: u8,
        reserved_13: u8,
        d6_writes: Vec<(u16, Vec<u8>)>,
    }

    struct ReservedRestoreSimTransport(Arc<Mutex<ReservedRestoreSimState>>);

    impl Transport for ReservedRestoreSimTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut st = self
                .0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            let key = st.inner.active_session_key();
            if expected_cmd == Command::SetLightState.as_u8() {
                let len = usize::from(request.get(4).copied().unwrap_or(0) ^ key);
                let addr = u16::from_le_bytes([
                    request.get(5).copied().unwrap_or(0) ^ key,
                    request.get(6).copied().unwrap_or(0) ^ key,
                ]);
                let payload: Vec<u8> = request
                    .get(8..8 + len)
                    .unwrap_or(&[])
                    .iter()
                    .map(|b| b ^ key)
                    .collect();
                st.d6_writes.push((addr, payload));
            }
            let mut rep = st.inner.exchange(request, expected_cmd)?;
            let active_key = st.inner.active_session_key();
            let r5 = st.reserved_5;
            let r13 = st.reserved_13;
            drop(st);
            if expected_cmd == Command::GetLightState.as_u8() {
                if let Some(slot) = rep.get_mut(8 + 5) {
                    *slot = r5 ^ active_key;
                }
                if let Some(slot) = rep.get_mut(8 + 13) {
                    *slot = r13 ^ active_key;
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .inner
                .reconnect()
        }
    }

    fn assert_no_d6_writes_to_reserved(writes: &[(u16, Vec<u8>)]) {
        for (addr, data) in writes {
            let start = usize::from(*addr);
            let end = start + data.len();
            assert!(
                !(start..end).contains(&5) && !(start..end).contains(&13),
                "unexpected 0xD6 write covering reserved palette slot: addr={start}, len={}",
                data.len()
            );
        }
    }

    #[test]
    fn fw_1_0_16_6_restore_lighting_preserves_mutated_reserved_slots_5_and_13() -> Result<()> {
        let temp = TempDirGuard::new("fw10166_restore_reserved")?;
        let store = BackupStore::new(temp.path());
        let sim = Arc::new(Mutex::new(ReservedRestoreSimState {
            inner: MockTransport::fw_1_0_16_6(),
            reserved_5: 0x55,
            reserved_13: 0x55,
            d6_writes: Vec::new(),
        }));
        let session = HidSession::from_transport(ReservedRestoreSimTransport(Arc::clone(&sim)));

        // Seed mock's backing reserved slots 5 & 13 to 0x55 before taking backup.
        let _ = session.write_frame(Command::SetLightState, 5, 0, &[0x55])?;
        let _ = session.write_frame(Command::SetLightState, 13, 0, &[0x55])?;
        let patch = LightingPatch {
            main: Some(MainLightingPatch {
                brightness: Some(70),
                color: Some("#112233".to_owned()),
                ..MainLightingPatch::default()
            }),
            side: Some(SideLightingPatch {
                brightness: Some(75),
                color: Some("#445566".to_owned()),
                ..SideLightingPatch::default()
            }),
            ..LightingPatch::default()
        };
        let mut_res = set_lighting(&session, &store, &patch, false)?;
        let backup_id = mut_res
            .backup_id
            .ok_or_else(|| Error::Backup("missing lighting backup_id".to_owned()))?;
        let backup_rec = store.load(&backup_id)?;
        assert_eq!(backup_rec.raw_bytes.get(5).copied(), Some(0x55));
        assert_eq!(backup_rec.raw_bytes.get(13).copied(), Some(0x55));

        // Firmware mutates reserved palette bytes 5 & 13 from 0x55 -> 0x99.
        let _ = session.write_frame(Command::SetLightState, 5, 0, &[0x99])?;
        let _ = session.write_frame(Command::SetLightState, 13, 0, &[0x99])?;
        {
            let mut st = sim
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            st.reserved_5 = 0x99;
            st.reserved_13 = 0x99;
            st.d6_writes.clear();
        }

        let restored = restore_lighting(&session, &store, Some(&backup_id), false)?;
        assert!(restored.applied);
        assert!(restored.verified);
        assert!(!restored.diff.iter().any(|d| d.field.ends_with(".palette")));

        {
            let mut st = sim
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            assert_no_d6_writes_to_reserved(&st.d6_writes);
            let hw = st.inner.light_state(0).unwrap_or(&[]);
            assert_eq!(hw.get(5).copied(), Some(0x99));
            assert_eq!(hw.get(13).copied(), Some(0x99));
            assert_eq!(hw.get(..5), backup_rec.raw_bytes.get(..5));
            assert_eq!(hw.get(6..13), backup_rec.raw_bytes.get(6..13));
            assert_eq!(hw.get(14..17), backup_rec.raw_bytes.get(14..17));
            st.d6_writes.clear();
        }

        // Only reserved bytes differ now -> restore_backup returns unchanged with zero 0xD6 writes.
        let noop = crate::domain::restore_backup(&session, &store, &backup_id, false)?;
        assert_eq!(noop, MutationResult::unchanged());
        assert!(
            sim.lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
                .d6_writes
                .is_empty()
        );
        Ok(())
    }

    struct LightFaultTransport {
        inner: MockTransport,
        override_light_count: Option<u8>,
        truncate_light_state_to: Option<usize>,
        corrupt_22b_readback_byte: Option<usize>,
    }

    impl Transport for LightFaultTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            let key = self.inner.active_session_key();
            if expected_cmd == Command::GetLightCount.as_u8()
                && let Some(count) = self.override_light_count
            {
                if let Some(slot) = rep.get_mut(8) {
                    *slot = count ^ key;
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            if expected_cmd == Command::GetLightState.as_u8() {
                if let Some(short_len) = self.truncate_light_state_to {
                    let len_u8 = u8::try_from(short_len).unwrap_or(0);
                    if let Some(slot) = rep.get_mut(4) {
                        *slot = len_u8 ^ key;
                    }
                    let sum = crate::protocol::checksum(&rep);
                    if let Some(slot) = rep.get_mut(3) {
                        *slot = sum;
                    }
                }
                if let Some(idx) = self.corrupt_22b_readback_byte
                    && self
                        .inner
                        .tx_commands()
                        .contains(&Command::SetLightState.as_u8())
                {
                    if let Some(slot) = rep.get_mut(8 + idx) {
                        *slot ^= 0x01;
                    }
                    let sum = crate::protocol::checksum(&rep);
                    if let Some(slot) = rep.get_mut(3) {
                        *slot = sum;
                    }
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn set_lighting_validates_palette_bounds() -> Result<()> {
        let temp = TempDirGuard::new("palette_bounds")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        for bad_pal in [8u8, 255] {
            assert!(matches!(
                set_lighting(
                    &session,
                    &store,
                    &LightingPatch {
                        main: Some(MainLightingPatch {
                            palette: Some(bad_pal),
                            ..MainLightingPatch::default()
                        }),
                        ..LightingPatch::default()
                    },
                    false,
                ),
                Err(Error::Validation(_))
            ));
            assert!(matches!(
                set_lighting(
                    &session,
                    &store,
                    &LightingPatch {
                        side: Some(SideLightingPatch {
                            palette: Some(bad_pal),
                            ..SideLightingPatch::default()
                        }),
                        ..LightingPatch::default()
                    },
                    false,
                ),
                Err(Error::Validation(_))
            ));
        }

        let ok = set_lighting(
            &session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    palette: Some(7),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            true,
        )?;
        assert!(!ok.applied);
        assert_eq!(ok.diff.len(), 1);
        assert!(store.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn set_lighting_rejects_conflicting_field_pairs() -> Result<()> {
        let temp = TempDirGuard::new("patch_conflicts")?;
        let store = BackupStore::new(temp.path());
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());

        let conflict_patches = [
            LightingPatch {
                main: Some(MainLightingPatch {
                    effect: Some("Static".to_owned()),
                    effect_id: Some(1),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            LightingPatch {
                side: Some(SideLightingPatch {
                    effect: Some("Static".to_owned()),
                    effect_id: Some(0),
                    ..SideLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            LightingPatch {
                main: Some(MainLightingPatch {
                    speed: Some(4),
                    raw_speed: Some(4),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            LightingPatch {
                main: Some(MainLightingPatch {
                    mode_flag: Some(0),
                    is_rgb: Some(true),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            LightingPatch {
                shape: Some(ShapeLightingPatch {
                    shape: Some("Heart".to_owned()),
                    shape_id: Some(3),
                    ..ShapeLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
        ];
        for patch in &conflict_patches {
            assert!(
                matches!(
                    set_lighting(&session, &store, patch, false),
                    Err(Error::Validation(_))
                ),
                "expected validation error for conflicting patch {patch:?}"
            );
        }
        assert!(store.list()?.is_empty());
        Ok(())
    }

    #[test]
    fn lighting_protocol_errors_light_count_truncated_reply_and_22b_verify_mismatch() -> Result<()>
    {
        let temp = TempDirGuard::new("light_proto_errs")?;
        let store = BackupStore::new(temp.path());

        // 1. GetLightCount != 104
        let bad_count_session = HidSession::from_transport(LightFaultTransport {
            inner: MockTransport::fw_2_0_0_7(),
            override_light_count: Some(99),
            truncate_light_state_to: None,
            corrupt_22b_readback_byte: None,
        });
        assert!(matches!(
            get_lighting(&bad_count_session, None),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            set_per_key_rgb(
                &bad_count_session,
                &store,
                &[PerKeyColorSpec::key("ESC", "#ff0000")],
                None,
                false,
            ),
            Err(Error::Protocol(_))
        ));

        // 2. Truncated GetLightState (< 22 bytes on 2.0.0.7 and < 17 bytes on 1.0.14.6)
        let trunc_22_session = HidSession::from_transport(LightFaultTransport {
            inner: MockTransport::fw_2_0_0_7(),
            override_light_count: None,
            truncate_light_state_to: Some(21),
            corrupt_22b_readback_byte: None,
        });
        assert!(matches!(
            get_lighting(&trunc_22_session, None),
            Err(Error::Protocol(_))
        ));

        let trunc_17_session = HidSession::from_transport(LightFaultTransport {
            inner: MockTransport::fw_1_0_14_6(),
            override_light_count: None,
            truncate_light_state_to: Some(16),
            corrupt_22b_readback_byte: None,
        });
        assert!(matches!(
            get_lighting(&trunc_17_session, None),
            Err(Error::Protocol(_))
        ));

        // 3. Read-back mismatch on 22-byte schema (byte 18 = shape R)
        let bad_verify_22 = HidSession::from_transport(LightFaultTransport {
            inner: MockTransport::fw_2_0_0_7(),
            override_light_count: None,
            truncate_light_state_to: None,
            corrupt_22b_readback_byte: Some(18),
        });
        assert!(matches!(
            set_lighting(
                &bad_verify_22,
                &store,
                &LightingPatch {
                    shape: Some(ShapeLightingPatch {
                        color: Some("#123456".to_owned()),
                        ..ShapeLightingPatch::default()
                    }),
                    ..LightingPatch::default()
                },
                false,
            ),
            Err(Error::Protocol(_))
        ));
        Ok(())
    }

    struct DelayedEffectTransport {
        inner: MockTransport,
        stale_reads_remaining: usize,
        stale_effect: u8,
    }

    impl Transport for DelayedEffectTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::GetLightState.as_u8()
                && self
                    .inner
                    .tx_commands()
                    .contains(&Command::SetLightState.as_u8())
                && self.stale_reads_remaining > 0
            {
                self.stale_reads_remaining -= 1;
                let key = self.inner.active_session_key();
                if let Some(slot) = rep.get_mut(8) {
                    *slot = self.stale_effect ^ key;
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn set_lighting_polls_through_firmware_effect_commit_latency_and_fails_when_persistent()
    -> Result<()> {
        let temp = TempDirGuard::new("delayed_d6")?;
        let store = BackupStore::new(temp.path());

        // Settles on attempt 3 -> succeeds cleanly.
        let settles = HidSession::from_transport(DelayedEffectTransport {
            inner: MockTransport::fw_2_0_0_7(),
            stale_reads_remaining: 2,
            stale_effect: 17,
        });
        let ok = set_lighting(
            &settles,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect: Some("Custom".to_owned()),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        assert!(ok.applied);
        assert!(ok.verified);

        // Persistently stale beyond LIGHT_STATE_VERIFY_ATTEMPTS -> fails closed.
        let stuck = HidSession::from_transport(DelayedEffectTransport {
            inner: MockTransport::fw_2_0_0_7(),
            stale_reads_remaining: 10,
            stale_effect: 17,
        });
        let err = set_lighting(
            &stuck,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect: Some("Custom".to_owned()),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(err, Err(Error::Protocol(_))));
        Ok(())
    }

    struct BrightnessScalingTransport {
        inner: MockTransport,
        override_rgb: Option<[u8; 3]>,
    }

    impl Transport for BrightnessScalingTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::GetLightState.as_u8()
                && self
                    .inner
                    .tx_commands()
                    .contains(&Command::SetLightState.as_u8())
                && let Some(rgb) = self.override_rgb
            {
                let key = self.inner.active_session_key();
                for (i, byte) in rgb.into_iter().enumerate() {
                    if let Some(slot) = rep.get_mut(8 + 6 + i) {
                        *slot = byte ^ key;
                    }
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn set_lighting_allows_proportional_main_rgb_rescaling_when_only_brightness_changes()
    -> Result<()> {
        let temp = TempDirGuard::new("br_rescale")?;
        let store = BackupStore::new(temp.path());

        // 0x400035 at br=25 -> 0x59004a at br=35 (observed live on FW 2.0.0.7).
        let scaled_session = HidSession::from_transport(BrightnessScalingTransport {
            inner: MockTransport::fw_2_0_0_7(),
            override_rgb: Some([0x59, 0x00, 0x4a]),
        });
        let ok = set_lighting(
            &scaled_session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    brightness: Some(35),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        assert!(ok.applied);
        assert!(ok.verified);

        // Wildly mismatched RGB ([0xff, 0xff, 0xff]) still fails closed.
        let bad_session = HidSession::from_transport(BrightnessScalingTransport {
            inner: MockTransport::fw_2_0_0_7(),
            override_rgb: Some([0xff, 0xff, 0xff]),
        });
        let err = set_lighting(
            &bad_session,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    brightness: Some(35),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        );
        assert!(matches!(err, Err(Error::Protocol(_))));
        Ok(())
    }

    struct LiveMonitorPerKeyTransport {
        inner: MockTransport,
        tick: u8,
        scale_custom_to: Option<[u8; 3]>,
        ignore_writes: bool,
    }

    impl Transport for LiveMonitorPerKeyTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            if expected_cmd == Command::SetSignalColor.as_u8() && self.ignore_writes {
                let mut req_copy = *request;
                if let Some(flag) = req_copy.get_mut(0) {
                    *flag = 0xAA;
                }
                return Ok(req_copy);
            }
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::GetKeyLightColor.as_u8() {
                let key = self.inner.active_session_key();
                let len = usize::from(rep.get(4).copied().unwrap_or(0) ^ key);
                let addr = u16::from_le_bytes([
                    rep.get(5).copied().unwrap_or(0) ^ key,
                    rep.get(6).copied().unwrap_or(0) ^ key,
                ]);
                // Mutate side LEDs 84..103 (bytes 252..312) to simulate live Time animation.
                self.tick = self.tick.wrapping_add(1);
                for i in 0..len {
                    let abs = usize::from(addr) + i;
                    if abs >= PER_KEY_MAIN_KEY_LED_COUNT * 3 {
                        if let Some(slot) = rep.get_mut(8 + i) {
                            *slot = self.tick ^ key;
                        }
                    } else if let Some(scaled) = self.scale_custom_to
                        && let Some(&scaled_byte) = scaled.get(abs % 3)
                        && let Some(slot) = rep.get_mut(8 + i)
                    {
                        let plain = *slot ^ key;
                        if plain != 0 {
                            *slot = scaled_byte ^ key;
                        }
                    }
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn per_key_rgb_handles_custom_pwm_scaling_animating_side_leds_and_non_custom_honesty()
    -> Result<()> {
        let temp = TempDirGuard::new("pk_live_sim")?;
        let store = BackupStore::new(temp.path());

        // 1. In non-Custom mode (Gaming=17), if 0xD2 shows Gaming LEDs instead of Custom writes,
        //    set_per_key_rgb returns applied=true, verified=false honestly.
        let non_custom = HidSession::from_transport(LiveMonitorPerKeyTransport {
            inner: MockTransport::fw_2_0_0_7(),
            tick: 1,
            scale_custom_to: None,
            ignore_writes: true,
        });
        let nc_res = set_per_key_rgb(
            &non_custom,
            &store,
            &[PerKeyColorSpec::key("B", "#00ff44")],
            None,
            false,
        )?;
        assert!(nc_res.applied);
        assert!(!nc_res.verified);

        // 2. In Custom mode (21) with brightness scaling (#00ff44 -> #00320d) and animating side LEDs,
        //    both set_per_key_rgb and restore_lighting succeed with verified=true.
        // Switch mock to Custom (21) via SetLightState.
        let custom_sess = HidSession::from_transport(LiveMonitorPerKeyTransport {
            inner: MockTransport::fw_2_0_0_7(),
            tick: 1,
            scale_custom_to: Some([0x00, 0x32, 0x0d]),
            ignore_writes: false,
        });
        let _ = set_lighting(
            &custom_sess,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(EFFECT_ID_SIGNAL_CUSTOM),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        let pk_ok = set_per_key_rgb(
            &custom_sess,
            &store,
            &[PerKeyColorSpec::key("B", "#00ff44")],
            None,
            false,
        )?;
        assert!(pk_ok.applied);
        assert!(pk_ok.verified);
        let pk_bkp = pk_ok
            .backup_id
            .ok_or_else(|| Error::Backup("missing backup_id".to_owned()))?;
        let rest_ok = restore_lighting(&custom_sess, &store, Some(&pk_bkp), false)?;
        assert!(rest_ok.applied);
        assert!(rest_ok.verified);

        // 3. In Custom mode (21), if painted LED reads back black, fail closed with Error::Protocol.
        let dead_led_sess = HidSession::from_transport(LiveMonitorPerKeyTransport {
            inner: MockTransport::fw_2_0_0_7(),
            tick: 1,
            scale_custom_to: None,
            ignore_writes: true,
        });
        let _ = set_lighting(
            &dead_led_sess,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(EFFECT_ID_SIGNAL_CUSTOM),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        let dead_err = set_per_key_rgb(
            &dead_led_sess,
            &store,
            &[PerKeyColorSpec::key("B", "#00ff44")],
            None,
            false,
        );
        assert!(matches!(dead_err, Err(Error::Protocol(_))));
        Ok(())
    }

    struct PerKeyLedOverrideTransport {
        inner: MockTransport,
        led_idx: u8,
        override_rgb: [u8; 3],
    }

    impl Transport for PerKeyLedOverrideTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::GetKeyLightColor.as_u8()
                && self
                    .inner
                    .tx_commands()
                    .contains(&Command::SetSignalColor.as_u8())
            {
                let key = self.inner.active_session_key();
                let len = usize::from(rep.get(4).copied().unwrap_or(0) ^ key);
                let addr = usize::from(u16::from_le_bytes([
                    rep.get(5).copied().unwrap_or(0) ^ key,
                    rep.get(6).copied().unwrap_or(0) ^ key,
                ]));
                let target_start = usize::from(self.led_idx) * 3;
                for (ch, byte) in self.override_rgb.into_iter().enumerate() {
                    let abs = target_start + ch;
                    if (addr..addr + len).contains(&abs)
                        && let Some(slot) = rep.get_mut(8 + (abs - addr))
                    {
                        *slot = byte ^ key;
                    }
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn per_key_rgb_passes_real_fw_2_0_0_7_pwm_scaling() -> Result<()> {
        let temp = TempDirGuard::new("pk_real_scaling")?;
        let store = BackupStore::new(temp.path());

        // Real FW 2.0.0.7 scaling cases pass (including low brightness 1% small channels).
        for (expected, actual, brightness) in [
            ([0x00, 0xff, 0x44], [0x00, 0x32, 0x0d], 25u8),
            ([0x00, 0xff, 0x44], [0x00, 0xc8, 0x35], 100u8),
            ([0xff, 0xff, 0xff], [0x32, 0x32, 0x32], 25u8),
            ([0xff, 0xff, 0xff], [0xc8, 0xc8, 0xc8], 100u8),
            ([0xff, 0x22, 0x00], [0x32, 0x06, 0x00], 25u8),
            ([0xff, 0x22, 0x00], [0xc8, 0x1a, 0x00], 100u8),
            ([0x00, 0xff, 0x44], [0x00, 0x02, 0x00], 1u8),
            ([0x10, 0x10, 0x10], [0x00, 0x00, 0x00], 1u8),
            ([0x00, 0x44, 0xff], [0x00, 0x1b, 0x66], 40u8),
        ] {
            assert!(
                per_key_led_matches_scaled(expected, actual, brightness),
                "expected {expected:?} -> {actual:?} @ {brightness}% to pass"
            );
        }

        // End-to-end set_per_key_rgb pass at 100% brightness (#00ff44 -> #00c835).
        let ok_100 = HidSession::from_transport(PerKeyLedOverrideTransport {
            inner: MockTransport::fw_2_0_0_7(),
            led_idx: 64,
            override_rgb: [0x00, 0xc8, 0x35],
        });
        let _ = set_lighting(
            &ok_100,
            &store,
            &LightingPatch {
                main: Some(MainLightingPatch {
                    effect_id: Some(EFFECT_ID_SIGNAL_CUSTOM),
                    brightness: Some(100),
                    ..MainLightingPatch::default()
                }),
                ..LightingPatch::default()
            },
            false,
        )?;
        let res_100 = set_per_key_rgb(
            &ok_100,
            &store,
            &[PerKeyColorSpec::key("B", "#00ff44")],
            None,
            false,
        )?;
        assert!(res_100.applied);
        assert!(res_100.verified);
        Ok(())
    }

    #[test]
    fn per_key_rgb_fails_closed_on_dropped_or_swapped_channels() -> Result<()> {
        let temp = TempDirGuard::new("pk_ratio_checks")?;
        let store = BackupStore::new(temp.path());

        // End-to-end set_per_key_rgb failures at 100% brightness in Custom mode:
        // #ffffff -> #ff0000, #ff8000 -> #00ff00, #ff2200 -> #22ff00, #ffffff -> #010101.
        for (paint_hex, read_back_rgb) in [
            ("#ffffff", [0xff, 0x00, 0x00]),
            ("#ff8000", [0x00, 0xff, 0x00]),
            ("#ff2200", [0x22, 0xff, 0x00]),
            ("#ff2200", [0xc8, 0x00, 0x00]),
            ("#ffffff", [0x01, 0x01, 0x01]),
        ] {
            let sess = HidSession::from_transport(PerKeyLedOverrideTransport {
                inner: MockTransport::fw_2_0_0_7(),
                led_idx: 64,
                override_rgb: read_back_rgb,
            });
            let _ = set_lighting(
                &sess,
                &store,
                &LightingPatch {
                    main: Some(MainLightingPatch {
                        effect_id: Some(EFFECT_ID_SIGNAL_CUSTOM),
                        brightness: Some(100),
                        ..MainLightingPatch::default()
                    }),
                    ..LightingPatch::default()
                },
                false,
            )?;
            let err = set_per_key_rgb(
                &sess,
                &store,
                &[PerKeyColorSpec::key("B", paint_hex)],
                None,
                false,
            );
            assert!(
                matches!(err, Err(Error::Protocol(_))),
                "expected Error::Protocol for {paint_hex} reading back {read_back_rgb:?}, got {err:?}"
            );
        }

        // Also verify 25% brightness catches swapped channels (#ff2200 -> #063200) and dropped green (#320000).
        for bad_25 in [[0x06, 0x32, 0x00], [0x32, 0x00, 0x00]] {
            let sess = HidSession::from_transport(PerKeyLedOverrideTransport {
                inner: MockTransport::fw_2_0_0_7(),
                led_idx: 64,
                override_rgb: bad_25,
            });
            let _ = set_lighting(
                &sess,
                &store,
                &LightingPatch {
                    main: Some(MainLightingPatch {
                        effect_id: Some(EFFECT_ID_SIGNAL_CUSTOM),
                        ..MainLightingPatch::default()
                    }),
                    ..LightingPatch::default()
                },
                false,
            )?;
            let err = set_per_key_rgb(
                &sess,
                &store,
                &[PerKeyColorSpec::key("B", "#ff2200")],
                None,
                false,
            );
            assert!(matches!(err, Err(Error::Protocol(_))));
        }

        Ok(())
    }

    struct Br0To50Transport {
        inner: MockTransport,
        armed: Arc<std::sync::atomic::AtomicBool>,
        saw_d6_while_armed: bool,
        override_rgb_after_set: Option<[u8; 3]>,
        corrupt_byte_idx: Option<usize>,
    }

    impl Transport for Br0To50Transport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut rep = self.inner.exchange(request, expected_cmd)?;
            if expected_cmd == Command::SetLightState.as_u8() && self.armed.load(Ordering::SeqCst) {
                self.saw_d6_while_armed = true;
            }
            if expected_cmd == Command::GetLightState.as_u8() && self.saw_d6_while_armed {
                let key = self.inner.active_session_key();
                if let Some(rgb) = self.override_rgb_after_set {
                    for (i, byte) in rgb.into_iter().enumerate() {
                        if let Some(slot) = rep.get_mut(8 + 6 + i) {
                            *slot = byte ^ key;
                        }
                    }
                }
                if let Some(idx) = self.corrupt_byte_idx
                    && let Some(slot) = rep.get_mut(8 + idx)
                {
                    *slot ^= 0x01;
                }
                let sum = crate::protocol::checksum(&rep);
                if let Some(slot) = rep.get_mut(3) {
                    *slot = sum;
                }
            }
            Ok(rep)
        }

        fn reconnect(&mut self) -> Result<()> {
            self.inner.reconnect()
        }
    }

    #[test]
    fn set_lighting_br0_to_50_handles_unpredictable_rgb_without_bypassing_other_bytes() -> Result<()>
    {
        use std::sync::atomic::AtomicBool;

        let temp = TempDirGuard::new("br0_to_50")?;
        let store = BackupStore::new(temp.path());

        let set_br0 = |sess: &HidSession, color: Option<&str>| -> Result<()> {
            let _ = set_lighting(
                sess,
                &store,
                &LightingPatch {
                    main: Some(MainLightingPatch {
                        brightness: Some(0),
                        color: color.map(str::to_owned),
                        ..MainLightingPatch::default()
                    }),
                    ..LightingPatch::default()
                },
                false,
            )?;
            Ok(())
        };

        let set_br50 = |sess: &HidSession| -> Result<MutationResult> {
            set_lighting(
                sess,
                &store,
                &LightingPatch {
                    main: Some(MainLightingPatch {
                        brightness: Some(50),
                        ..MainLightingPatch::default()
                    }),
                    ..LightingPatch::default()
                },
                false,
            )
        };

        // 1. old_brightness=0 with old_rgb!=0 -> 50 (no main.color), preserving old_rgb -> verified: true.
        let armed_exact = Arc::new(AtomicBool::new(false));
        let exact_sess = HidSession::from_transport(Br0To50Transport {
            inner: MockTransport::fw_2_0_0_7(),
            armed: Arc::clone(&armed_exact),
            saw_d6_while_armed: false,
            override_rgb_after_set: None,
            corrupt_byte_idx: None,
        });
        set_br0(&exact_sess, None)?;
        armed_exact.store(true, Ordering::SeqCst);
        let exact_res = set_br50(&exact_sess)?;
        assert!(exact_res.applied);
        assert!(exact_res.verified);

        // 2. old_brightness=0 with old_rgb!=0 -> 50 (no main.color), arbitrary [0xde, 0xad, 0xbe] -> verified: false (not true!).
        let armed_unverified = Arc::new(AtomicBool::new(false));
        let unverified_sess = HidSession::from_transport(Br0To50Transport {
            inner: MockTransport::fw_2_0_0_7(),
            armed: Arc::clone(&armed_unverified),
            saw_d6_while_armed: false,
            override_rgb_after_set: Some([0xde, 0xad, 0xbe]),
            corrupt_byte_idx: None,
        });
        set_br0(&unverified_sess, None)?;
        armed_unverified.store(true, Ordering::SeqCst);
        let unverified_res = set_br50(&unverified_sess)?;
        assert!(unverified_res.applied);
        assert!(!unverified_res.verified);

        // 3. Same 0->50 arbitrary RGB case, but byte 1 (main.brightness), byte 10 (side.brightness),
        //    or byte 18 (shape.color) is corrupted -> MUST still fail closed with Error::Protocol(_).
        for bad_byte in [1usize, 10usize, 18usize] {
            let armed_corrupt = Arc::new(AtomicBool::new(false));
            let corrupt_sess = HidSession::from_transport(Br0To50Transport {
                inner: MockTransport::fw_2_0_0_7(),
                armed: Arc::clone(&armed_corrupt),
                saw_d6_while_armed: false,
                override_rgb_after_set: Some([0xde, 0xad, 0xbe]),
                corrupt_byte_idx: Some(bad_byte),
            });
            set_br0(&corrupt_sess, None)?;
            armed_corrupt.store(true, Ordering::SeqCst);
            let err = set_br50(&corrupt_sess);
            assert!(
                matches!(err, Err(Error::Protocol(_))),
                "expected Error::Protocol when byte {bad_byte} corrupted during br 0->50, got {err:?}"
            );
        }

        // 4. old_brightness=0 with old_rgb==[0, 0, 0] -> 50 reading back [0xde, 0xad, 0xbe] -> fails closed.
        let armed_black = Arc::new(AtomicBool::new(false));
        let black_sess = HidSession::from_transport(Br0To50Transport {
            inner: MockTransport::fw_2_0_0_7(),
            armed: Arc::clone(&armed_black),
            saw_d6_while_armed: false,
            override_rgb_after_set: Some([0xde, 0xad, 0xbe]),
            corrupt_byte_idx: None,
        });
        set_br0(&black_sess, Some("#000000"))?;
        armed_black.store(true, Ordering::SeqCst);
        let black_err = set_br50(&black_sess);
        assert!(matches!(black_err, Err(Error::Protocol(_))));

        Ok(())
    }
}
