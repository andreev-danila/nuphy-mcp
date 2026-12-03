use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
    BackupCategory, BackupMetadata, DeleteMacroResult, FieldDiff, KeyBinding, KeymapLayerView,
    KeymapView, KnobLayerBinding, LightingView, MacroRegionView, MutationResult, PerKeyRgbView,
    SettingsSnapshot,
};
use crate::error::{Error, Result};
use crate::hid::DeviceSessionInfo;
use crate::protocol::keymap::{KEYCODE_CATALOG, KeycodeCategory};
use crate::protocol::lighting::{MainEffectInfo, ShapeInfo, SideEffectInfo};
use crate::protocol::macros::{MacroAction, MacroSlot, MacroStep, format_macro_keycode};
use crate::protocol::{AIR75_V3_PID, AccessoryMode, NUPHY_VID, OsMode};

pub(super) fn format_os_mode(mode: OsMode) -> String {
    match mode {
        OsMode::Mac => "mac".to_owned(),
        OsMode::Windows => "windows".to_owned(),
        OsMode::Unknown(raw) => format!("unknown(0x{raw:02x})"),
    }
}

pub(super) fn parse_optional_os_mode(input: Option<&str>) -> Result<Option<OsMode>> {
    let Some(raw) = input else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("mac") {
        Ok(Some(OsMode::Mac))
    } else if trimmed.eq_ignore_ascii_case("windows") || trimmed.eq_ignore_ascii_case("win") {
        Ok(Some(OsMode::Windows))
    } else {
        Err(Error::Validation(format!(
            "invalid os_mode '{trimmed}' (expected 'mac' or 'windows')"
        )))
    }
}

pub(super) fn format_accessory_mode(mode: AccessoryMode) -> String {
    match mode {
        AccessoryMode::Knob => "knob".to_owned(),
        AccessoryMode::Button => "button".to_owned(),
        AccessoryMode::Unknown(raw) => format!("unknown(0x{raw:02x})"),
    }
}

pub(super) fn parse_accessory_mode(input: &str) -> Result<AccessoryMode> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("knob") {
        Ok(AccessoryMode::Knob)
    } else if trimmed.eq_ignore_ascii_case("button") {
        Ok(AccessoryMode::Button)
    } else {
        Err(Error::Validation(format!(
            "invalid accessory mode '{trimmed}' (expected 'knob' or 'button')"
        )))
    }
}

pub(super) fn mcp_format_keycode_name(raw: &str) -> String {
    raw.strip_prefix("KC_").unwrap_or(raw).to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DeviceMatrixDto {
    pub(super) rows: u8,
    pub(super) cols: u8,
    pub(super) layer_count: u8,
    pub(super) layers_per_mode: u8,
    pub(super) extra_entries: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct DeviceCapabilitiesDto {
    pub(super) light_state_len: u8,
    pub(super) decorative_lighting: bool,
    pub(super) per_key_rgb: bool,
    pub(super) macros: bool,
    pub(super) sleep_config: bool,
    pub(super) accessory_mode: bool,
    pub(super) reserved_palette_indices: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DeviceInfoDto {
    pub(super) connected: bool,
    pub(super) vendor_id: String,
    pub(super) product_id: String,
    pub(super) firmware_version: String,
    pub(super) os_mode: String,
    pub(super) matrix: DeviceMatrixDto,
    pub(super) capabilities: DeviceCapabilitiesDto,
}

impl From<&DeviceSessionInfo> for DeviceInfoDto {
    fn from(info: &DeviceSessionInfo) -> Self {
        Self {
            connected: true,
            vendor_id: format!("0x{NUPHY_VID:04x}"),
            product_id: format!("0x{AIR75_V3_PID:04x}"),
            firmware_version: info.firmware.version.clone(),
            os_mode: format_os_mode(info.base.mode),
            matrix: DeviceMatrixDto {
                rows: info.base.rows,
                cols: info.base.cols,
                layer_count: info.base.layer_count,
                layers_per_mode: info.base.layers_per_mode,
                extra_entries: info.base.extra_entries,
            },
            capabilities: DeviceCapabilitiesDto {
                light_state_len: info.capabilities.light_state_len,
                decorative_lighting: info.capabilities.has_decorative_lighting,
                per_key_rgb: info.capabilities.supports_per_key_rgb,
                macros: info.capabilities.supports_macros,
                sleep_config: info.capabilities.supports_sleep_config,
                accessory_mode: info.capabilities.supports_accessory_mode,
                reserved_palette_indices: info.capabilities.reserved_palette_indices.to_vec(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct SettingsDto {
    pub(super) auto_sleep: bool,
    pub(super) level1_minutes: u8,
    pub(super) level2_minutes: u8,
    pub(super) reserved_byte: u8,
    pub(super) accessory: String,
    pub(super) app_define_size: u16,
}

impl From<&SettingsSnapshot> for SettingsDto {
    fn from(snap: &SettingsSnapshot) -> Self {
        Self {
            auto_sleep: snap.sleep.auto_sleep_enabled,
            level1_minutes: snap.sleep.level1_minutes,
            level2_minutes: snap.sleep.level2_minutes,
            reserved_byte: snap.sleep.reserved,
            accessory: format_accessory_mode(snap.accessory),
            app_define_size: snap.app_define_size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MainLightingDto {
    pub(super) effect: String,
    pub(super) effect_id: u8,
    pub(super) enum_name: String,
    pub(super) brightness: u8,
    pub(super) speed: u8,
    pub(super) raw_speed: u8,
    pub(super) direction: u8,
    pub(super) mode_flag: u8,
    pub(super) is_rgb: bool,
    pub(super) palette: u8,
    pub(super) color: String,
    pub(super) rgb: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct SideLightingDto {
    pub(super) effect: String,
    pub(super) effect_id: u8,
    pub(super) enum_name: String,
    pub(super) brightness: u8,
    pub(super) speed: u8,
    pub(super) raw_speed: u8,
    pub(super) mode_flag: u8,
    pub(super) is_rgb: bool,
    pub(super) palette: u8,
    pub(super) color: String,
    pub(super) rgb: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DecorativeLightingDto {
    pub(super) shape_id: u8,
    pub(super) shape: String,
    pub(super) color: String,
    pub(super) rgb: [u8; 3],
    pub(super) speed: u8,
    pub(super) raw_speed: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct LightingDto {
    pub(super) firmware_version: String,
    pub(super) os_mode: String,
    pub(super) profile_handle: u8,
    pub(super) byte_len: usize,
    pub(super) main: MainLightingDto,
    pub(super) side: SideLightingDto,
    pub(super) decorative: Option<DecorativeLightingDto>,
    pub(super) per_key_rgb: Option<PerKeyRgbView>,
    pub(super) raw_hex: String,
}

impl From<&LightingView> for LightingDto {
    fn from(view: &LightingView) -> Self {
        Self {
            firmware_version: view.firmware_version.clone(),
            os_mode: format_os_mode(view.os_mode),
            profile_handle: view.profile_handle,
            byte_len: view.schema.byte_len(),
            main: MainLightingDto {
                effect: view.main.effect_name.clone(),
                effect_id: view.main.effect_id,
                enum_name: view.main.enum_name.clone(),
                brightness: view.main.brightness,
                speed: view.main.speed,
                raw_speed: view.main.raw_speed,
                direction: view.main.direction,
                mode_flag: view.main.mode_flag,
                is_rgb: view.main.is_rgb,
                palette: view.main.palette,
                color: view.main.color.clone(),
                rgb: view.main.rgb,
            },
            side: SideLightingDto {
                effect: view.side.effect_name.clone(),
                effect_id: view.side.effect_id,
                enum_name: view.side.enum_name.clone(),
                brightness: view.side.brightness,
                speed: view.side.speed,
                raw_speed: view.side.raw_speed,
                mode_flag: view.side.mode_flag,
                is_rgb: view.side.is_rgb,
                palette: view.side.palette,
                color: view.side.color.clone(),
                rgb: view.side.rgb,
            },
            decorative: view.shape.as_ref().map(|sh| DecorativeLightingDto {
                shape_id: sh.shape_id,
                shape: sh.shape_name.clone(),
                color: sh.color.clone(),
                rgb: sh.rgb,
                speed: sh.speed,
                raw_speed: sh.raw_speed,
            }),
            per_key_rgb: view.per_key_rgb.clone(),
            raw_hex: view.raw_hex.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DeviceStateDto {
    pub(super) device: DeviceInfoDto,
    pub(super) settings: SettingsDto,
    pub(super) lighting: LightingDto,
    pub(super) modified_key_count: usize,
    pub(super) active_macro_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct FieldDiffDto {
    pub(super) field: String,
    pub(super) before: Value,
    pub(super) after: Value,
}

fn parse_diff_value(raw: &str) -> Value {
    if raw == "true" {
        return Value::Bool(true);
    }
    if raw == "false" {
        return Value::Bool(false);
    }
    let is_plain_uint = raw == "0"
        || (!raw.is_empty() && !raw.starts_with('0') && raw.bytes().all(|b| b.is_ascii_digit()));
    if is_plain_uint && let Ok(num) = raw.parse::<u64>() {
        return Value::from(num);
    }
    Value::String(raw.to_owned())
}

impl From<&FieldDiff> for FieldDiffDto {
    fn from(diff: &FieldDiff) -> Self {
        Self {
            field: diff.field.clone(),
            before: parse_diff_value(&diff.before),
            after: parse_diff_value(&diff.after),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MutationResultDto {
    pub(super) applied: bool,
    pub(super) backup_id: Option<String>,
    pub(super) diff: Vec<FieldDiffDto>,
    pub(super) verified: bool,
}

impl From<&MutationResult> for MutationResultDto {
    fn from(res: &MutationResult) -> Self {
        Self {
            applied: res.applied,
            backup_id: res.backup_id.clone(),
            diff: res.diff.iter().map(FieldDiffDto::from).collect(),
            verified: res.verified,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct KnobDto {
    pub(super) cw: String,
    pub(super) ccw: String,
    pub(super) press: String,
}

impl From<&KnobLayerBinding> for KnobDto {
    fn from(knob: &KnobLayerBinding) -> Self {
        Self {
            cw: mcp_format_keycode_name(&knob.cw.keycode_name),
            ccw: mcp_format_keycode_name(&knob.ccw.keycode_name),
            press: mcp_format_keycode_name(&knob.press.keycode_name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct KeymapChangeViewDto {
    pub(super) layer: String,
    pub(super) key: String,
    pub(super) action: String,
    pub(super) default_action: String,
    pub(super) keycode_hex: String,
    pub(super) default_keycode_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct KeymapLayerDto {
    pub(super) keys: BTreeMap<String, String>,
    pub(super) knob: KnobDto,
    pub(super) changed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct KeymapResourceDto {
    pub(super) os_mode: String,
    pub(super) total_changed_count: usize,
    pub(super) layers: BTreeMap<String, KeymapLayerDto>,
    pub(super) knob: KnobDto,
    pub(super) modified_vs_default: Vec<KeymapChangeViewDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct GetKeymapDto {
    pub(super) os_mode: String,
    pub(super) active_os_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) layer: Option<String>,
    pub(super) total_changed_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) layers: Option<BTreeMap<String, KeymapLayerDto>>,
    pub(super) keys: BTreeMap<String, String>,
    pub(super) knob: KnobDto,
    pub(super) changes: Vec<KeymapChangeViewDto>,
}

fn key_alias_for_primary(primary: &str) -> Option<&'static str> {
    match primary {
        "LCTL" => Some("LCTRL"),
        "RCTL" => Some("RCTRL"),
        "LSFT" => Some("LSHIFT"),
        "RSFT" => Some("RSHIFT"),
        "LOPT" => Some("LALT"),
        "ALGR" => Some("RALT"),
        "LWIN" => Some("LGUI"),
        "KNOB_PRESS" => Some("KNOB"),
        _ => None,
    }
}

fn build_layer_keys_map(bindings: &[KeyBinding]) -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    for binding in bindings {
        let action = mcp_format_keycode_name(&binding.keycode_name);
        if let Some(alias) = key_alias_for_primary(&binding.key_name) {
            keys.insert(alias.to_owned(), action.clone());
        }
        keys.insert(binding.key_name.clone(), action);
    }
    keys
}

fn collect_layer_changes(layer: &KeymapLayerView) -> Vec<KeymapChangeViewDto> {
    layer
        .keys
        .iter()
        .filter(|b| b.changed)
        .map(|b| KeymapChangeViewDto {
            layer: layer.layer_name.clone(),
            key: b.key_name.clone(),
            action: mcp_format_keycode_name(&b.keycode_name),
            default_action: mcp_format_keycode_name(&b.default_keycode_name),
            keycode_hex: b.keycode_hex.clone(),
            default_keycode_hex: b.default_keycode_hex.clone(),
        })
        .collect()
}

fn build_layers_map(view: &KeymapView) -> BTreeMap<String, KeymapLayerDto> {
    let mut layers = BTreeMap::new();
    for (idx, layer) in view.layers.iter().enumerate() {
        let knob = view.knob_bindings.get(idx).map_or_else(
            || KnobDto {
                cw: String::new(),
                ccw: String::new(),
                press: String::new(),
            },
            KnobDto::from,
        );
        let dto = KeymapLayerDto {
            keys: build_layer_keys_map(&layer.keys),
            knob,
            changed_count: layer.changed_count,
        };
        if layer.layer_name == "mac.fn1" {
            layers.insert("mac.fn".to_owned(), dto.clone());
        } else if layer.layer_name == "windows.fn1" {
            layers.insert("windows.fn".to_owned(), dto.clone());
        }
        layers.insert(layer.layer_name.clone(), dto);
    }
    layers
}

const fn active_base_layer_name(mode: OsMode) -> &'static str {
    match mode {
        OsMode::Windows => "windows.base",
        OsMode::Mac | OsMode::Unknown(_) => "mac.base",
    }
}

impl KeymapResourceDto {
    pub(super) fn from_view(view: &KeymapView) -> Self {
        let base_name = active_base_layer_name(view.active_os_mode);
        let knob = view
            .knob_bindings
            .iter()
            .find(|k| k.layer_name == base_name)
            .or_else(|| view.knob_bindings.first())
            .map_or_else(
                || KnobDto {
                    cw: String::new(),
                    ccw: String::new(),
                    press: String::new(),
                },
                KnobDto::from,
            );
        let modified_vs_default = view.layers.iter().flat_map(collect_layer_changes).collect();
        Self {
            os_mode: format_os_mode(view.active_os_mode),
            total_changed_count: view.total_changed_count,
            layers: build_layers_map(view),
            knob,
            modified_vs_default,
        }
    }
}

impl GetKeymapDto {
    pub(super) fn from_view(view: &KeymapView, layer_filter: Option<&str>) -> Self {
        let os_mode = format_os_mode(view.active_os_mode);
        let changes: Vec<KeymapChangeViewDto> =
            view.layers.iter().flat_map(collect_layer_changes).collect();

        if layer_filter.is_some()
            && let Some(single) = view.layers.first()
        {
            let knob = view.knob_bindings.first().map_or_else(
                || KnobDto {
                    cw: String::new(),
                    ccw: String::new(),
                    press: String::new(),
                },
                KnobDto::from,
            );
            return Self {
                active_os_mode: os_mode.clone(),
                os_mode,
                layer: Some(single.layer_name.clone()),
                total_changed_count: view.total_changed_count,
                layers: None,
                keys: build_layer_keys_map(&single.keys),
                knob,
                changes,
            };
        }

        let base_name = active_base_layer_name(view.active_os_mode);
        let base_layer = view
            .layers
            .iter()
            .find(|l| l.layer_name == base_name)
            .or_else(|| view.layers.first());
        let keys = base_layer.map_or_else(BTreeMap::new, |l| build_layer_keys_map(&l.keys));
        let knob = view
            .knob_bindings
            .iter()
            .find(|k| k.layer_name == base_name)
            .or_else(|| view.knob_bindings.first())
            .map_or_else(
                || KnobDto {
                    cw: String::new(),
                    ccw: String::new(),
                    press: String::new(),
                },
                KnobDto::from,
            );

        Self {
            active_os_mode: os_mode.clone(),
            os_mode,
            layer: None,
            total_changed_count: view.total_changed_count,
            layers: Some(build_layers_map(view)),
            keys,
            knob,
            changes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MacroActionDto {
    pub(super) delay_ms: u16,
    pub(super) key_down: bool,
    pub(super) keycode: u8,
    pub(super) key: String,
}

impl From<&MacroAction> for MacroActionDto {
    fn from(act: &MacroAction) -> Self {
        Self {
            delay_ms: act.delay_ms,
            key_down: act.key_down,
            keycode: act.keycode,
            key: mcp_format_keycode_name(&format_macro_keycode(act.keycode)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MacroSlotDto {
    pub(super) id: u8,
    pub(super) action_count: usize,
    pub(super) actions: Vec<MacroActionDto>,
}

impl From<&MacroSlot> for MacroSlotDto {
    fn from(slot: &MacroSlot) -> Self {
        Self {
            id: slot.macro_id,
            action_count: slot.actions.len(),
            actions: slot.actions.iter().map(MacroActionDto::from).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MacrosDto {
    pub(super) os_mode: String,
    pub(super) max_slots: usize,
    pub(super) max_actions: usize,
    pub(super) used_actions: usize,
    pub(super) free_actions: usize,
    pub(super) macros: Vec<MacroSlotDto>,
}

impl From<&MacroRegionView> for MacrosDto {
    fn from(view: &MacroRegionView) -> Self {
        Self {
            os_mode: format_os_mode(view.os_mode),
            max_slots: crate::protocol::macros::MACRO_SLOTS,
            max_actions: view.max_actions,
            used_actions: view.used_actions,
            free_actions: view.free_actions,
            macros: view.slots.iter().map(MacroSlotDto::from).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct MacroKeyRefDto {
    pub(super) layer: u8,
    pub(super) layer_name: String,
    pub(super) key_index: u8,
    pub(super) key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DeleteMacroResultDto {
    pub(super) applied: bool,
    pub(super) backup_id: Option<String>,
    pub(super) diff: Vec<FieldDiffDto>,
    pub(super) verified: bool,
    pub(super) referencing_keys: Vec<MacroKeyRefDto>,
}

impl From<&DeleteMacroResult> for DeleteMacroResultDto {
    fn from(res: &DeleteMacroResult) -> Self {
        let mutation = MutationResultDto::from(&res.mutation);
        Self {
            applied: mutation.applied,
            backup_id: mutation.backup_id,
            diff: mutation.diff,
            verified: mutation.verified,
            referencing_keys: res
                .referencing_keys
                .iter()
                .map(|r| MacroKeyRefDto {
                    layer: r.layer,
                    layer_name: r.layer_name.clone(),
                    key_index: r.key_index,
                    key: r.key_name.clone(),
                })
                .collect(),
        }
    }
}

const fn default_step_delay_ms() -> u16 {
    10
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum MacroStepDto {
    KeyDown {
        key: String,
        #[serde(default = "default_step_delay_ms")]
        delay_ms: u16,
    },
    KeyUp {
        key: String,
        #[serde(default = "default_step_delay_ms")]
        delay_ms: u16,
    },
    Tap {
        key: String,
        #[serde(default = "default_step_delay_ms")]
        delay_ms: u16,
    },
    DelayMs {
        ms: u16,
    },
    Text {
        text: String,
        #[serde(default = "default_step_delay_ms")]
        delay_ms: u16,
    },
}

impl From<MacroStepDto> for MacroStep {
    fn from(dto: MacroStepDto) -> Self {
        match dto {
            MacroStepDto::KeyDown { key, delay_ms } => Self::KeyDown { key, delay_ms },
            MacroStepDto::KeyUp { key, delay_ms } => Self::KeyUp { key, delay_ms },
            MacroStepDto::Tap { key, delay_ms } => Self::Tap { key, delay_ms },
            MacroStepDto::DelayMs { ms } => Self::DelayMs(ms),
            MacroStepDto::Text { text, delay_ms } => Self::Text { text, delay_ms },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct BackupMetadataDto {
    pub(super) backup_id: String,
    pub(super) timestamp: String,
    pub(super) category: BackupCategory,
    pub(super) firmware_version: String,
    pub(super) os_mode: String,
    pub(super) byte_len: usize,
    pub(super) sha256: String,
    pub(super) note: Option<String>,
}

impl From<&BackupMetadata> for BackupMetadataDto {
    fn from(meta: &BackupMetadata) -> Self {
        Self {
            backup_id: meta.backup_id.clone(),
            timestamp: meta.timestamp_utc.clone(),
            category: meta.category,
            firmware_version: meta.firmware_version.clone(),
            os_mode: format_os_mode(meta.os_mode),
            byte_len: meta.byte_len,
            sha256: meta.sha256.clone(),
            note: meta.note.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct BackupsListDto {
    pub(super) backup_dir: String,
    pub(super) backups: Vec<BackupMetadataDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct KeycodeRefDto {
    pub(super) name: String,
    pub(super) qmk_name: String,
    pub(super) code_hex: String,
    pub(super) aliases: Vec<String>,
    pub(super) category: KeycodeCategory,
    pub(super) description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReferenceKeycodesDto {
    pub(super) keycodes: Vec<KeycodeRefDto>,
}

pub(super) fn build_reference_keycodes() -> ReferenceKeycodesDto {
    let mut keycodes = Vec::with_capacity(KEYCODE_CATALOG.len() + 40);
    for entry in KEYCODE_CATALOG {
        let name = match entry.name {
            "KC_LCTL" => "LCTRL".to_owned(),
            "KC_RCTL" => "RCTRL".to_owned(),
            other => mcp_format_keycode_name(other),
        };
        let mut aliases: Vec<String> = entry.aliases.iter().map(|s| (*s).to_owned()).collect();
        if entry.name != name && !aliases.iter().any(|a| a == entry.name) {
            aliases.insert(0, entry.name.to_owned());
        }
        keycodes.push(KeycodeRefDto {
            name,
            qmk_name: entry.name.to_owned(),
            code_hex: format!("0x{:04x}", entry.code),
            aliases,
            category: entry.category,
            description: entry.description.to_owned(),
        });
    }

    for layer in 0..8u8 {
        let code = 0x5220u16 | u16::from(layer);
        let name = format!("MO({layer})");
        keycodes.push(KeycodeRefDto {
            name: name.clone(),
            qmk_name: name,
            code_hex: format!("0x{code:04x}"),
            aliases: vec![format!("FN{layer}")],
            category: KeycodeCategory::LayerOp,
            description: format!("Momentarily activate layer {layer}"),
        });
    }

    for macro_id in 0..32u8 {
        let code = 0x7700u16 | u16::from(macro_id);
        let name = format!("MACRO({macro_id})");
        keycodes.push(KeycodeRefDto {
            name: name.clone(),
            qmk_name: name,
            code_hex: format!("0x{code:04x}"),
            aliases: Vec::new(),
            category: KeycodeCategory::Macro,
            description: format!("Trigger onboard macro slot {macro_id}"),
        });
    }

    ReferenceKeycodesDto { keycodes }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct PositionRefDto {
    pub(super) index: usize,
    pub(super) row: Option<u8>,
    pub(super) col: Option<u8>,
    pub(super) name: &'static str,
    pub(super) qmk_name: &'static str,
    pub(super) aliases: &'static [&'static str],
    pub(super) led_idx: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReferencePositionsDto {
    pub(super) rows: usize,
    pub(super) cols: usize,
    pub(super) keys: Vec<PositionRefDto>,
    pub(super) extras: Vec<PositionRefDto>,
}

pub(super) fn build_reference_positions() -> ReferencePositionsDto {
    let mut keys = Vec::new();
    let mut extras = Vec::new();
    for pos in crate::protocol::keymap::all_positions() {
        if pos.is_unused {
            continue;
        }
        let item = PositionRefDto {
            index: pos.index,
            row: pos.row,
            col: pos.col,
            name: pos.name,
            qmk_name: pos.qmk_name,
            aliases: pos.aliases,
            led_idx: pos.led_idx,
        };
        if pos.row.is_some() {
            keys.push(item);
        } else {
            extras.push(item);
        }
    }
    ReferencePositionsDto {
        rows: crate::protocol::keymap::MATRIX_ROWS,
        cols: crate::protocol::keymap::MATRIX_COLS,
        keys,
        extras,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct EffectBoundsDto {
    pub(super) brightness: [u8; 2],
    pub(super) speed: [u8; 2],
    pub(super) direction: [u8; 2],
    pub(super) shape_id: [u8; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReferenceEffectsDto {
    pub(super) main_effects: Vec<MainEffectInfo>,
    pub(super) side_effects: Vec<SideEffectInfo>,
    pub(super) shapes: Vec<ShapeInfo>,
    pub(super) bounds: EffectBoundsDto,
}

pub(super) fn build_reference_effects() -> ReferenceEffectsDto {
    ReferenceEffectsDto {
        main_effects: crate::protocol::lighting::MAIN_EFFECTS.to_vec(),
        side_effects: crate::protocol::lighting::SIDE_EFFECTS.to_vec(),
        shapes: crate::protocol::lighting::SHAPES.to_vec(),
        bounds: EffectBoundsDto {
            brightness: [0, crate::protocol::lighting::MAX_BRIGHTNESS],
            speed: [0, crate::protocol::lighting::MAX_SPEED],
            direction: [0, 1],
            shape_id: [0, crate::protocol::lighting::MAX_SHAPE_ID],
        },
    }
}
