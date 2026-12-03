//! Main, side, shape, and per-key RGB lighting protocol codecs (`0xD1`..`0xD8`).

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::protocol::frame::MAX_PAYLOAD_LEN;

/// Legacy S4 `GetLightState` (`0xD5`) byte length (`<= 1.0.16.6`).
pub const LIGHT_STATE_17_LEN: usize = 17;
/// Extended S4 `GetLightState` (`0xD5`) byte length (`>= 1.0.17.6`, incl. `2.0.0.7`).
pub const LIGHT_STATE_22_LEN: usize = 22;
/// Maximum lighting brightness percentage (`0..=100`).
pub const MAX_BRIGHTNESS: u8 = 100;
/// Maximum lighting speed value (`0..=4`, both UI and inverted wire encoding).
pub const MAX_SPEED: u8 = 4;
/// Maximum preset decorative shape ID (`0..=7`).
pub const MAX_SHAPE_ID: u8 = 7;
/// Maximum user-selectable lighting palette index (`0..=7`).
pub const MAX_PALETTE: u8 = 7;

/// Number of addressable key LEDs (`0..=83`) on Air75 V3.
pub const PER_KEY_KEY_LED_COUNT: usize = 84;
/// Number of addressable side LEDs (`84..=103`) on Air75 V3.
pub const PER_KEY_SIDE_LED_COUNT: usize = 20;
/// Total addressable LED count (`104`: `84` key + `20` side).
pub const PER_KEY_LED_COUNT: usize = PER_KEY_KEY_LED_COUNT + PER_KEY_SIDE_LED_COUNT;
/// Total `GetKeyLightColor` (`0xD2`) RGB table size (`104 * 3 = 312` bytes).
pub const PER_KEY_RGB_BYTES: usize = PER_KEY_LED_COUNT * 3;
/// Maximum `[led_idx, R, G, B]` tuples per `SetSignalColor` (`0xD8`) frame (`14 * 4 = 56`B).
pub const SIGNAL_COLOR_MAX_TUPLES_PER_BATCH: usize = MAX_PAYLOAD_LEN / 4;

/// Physical key matrix row count (`6`).
pub const MATRIX_ROWS: usize = 6;
/// Physical key matrix column count (`16`).
pub const MATRIX_COLS: usize = 16;
/// Total matrix cells (`6 * 16 = 96`).
pub const MATRIX_CELLS: usize = MATRIX_ROWS * MATRIX_COLS;
/// Total matrix + extra entries per layer (`98`).
pub const MATRIX_ENTRY_COUNT: usize = MATRIX_CELLS + 2;
/// Matrix index for Knob Press (`(3, 12)`), mapped to `led_idx = 83`.
pub const KNOB_PRESS_MATRIX_IDX: usize = 60;
/// Matrix index for `KNOB_CCW` (`extra 0`), mapped to `led_idx = 83`.
pub const KNOB_CCW_MATRIX_IDX: usize = 96;
/// Matrix index for `KNOB_CW` (`extra 1`), which has no physical LED (`None`).
pub const KNOB_CW_MATRIX_IDX: usize = 97;
/// Shared `led_idx` for Knob Press and `KNOB_CCW`.
pub const KNOB_SHARED_LED_IDX: u8 = 83;
/// Starting `led_idx` for the 20 side LEDs (`84..=103`).
pub const SIDE_LED_START_IDX: u8 = 84;

/// Main lighting effect ID for `SIGNAL_CUSTOM_MODE` (per-key RGB `0xD8`).
pub const EFFECT_ID_SIGNAL_CUSTOM: u8 = 21;
/// Main lighting effect ID for `PRESET_SHAPE_MODE` (22-byte decorative lighting).
pub const EFFECT_ID_PRESET_SHAPE: u8 = 22;

/// Unused matrix indices in Air75 V3's `6 x 16` matrix (`12` entries, no physical key or LED).
pub const UNUSED_MATRIX_INDICES: [usize; 12] = [15, 30, 46, 62, 65, 77, 83, 84, 85, 87, 88, 89];

/// Logical direction axis for directional main lighting effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectionKind {
    /// `UpOrDown` in `drive.nuphy.io` (`←` / `→`).
    Horizontal,
    /// `LeftOrRight` in `drive.nuphy.io` (`↑` / `↓`).
    Vertical,
}

/// Catalog entry for a main backlight effect (`1..=22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct MainEffectInfo {
    pub id: u8,
    pub enum_name: &'static str,
    pub i18n_key: &'static str,
    pub english_name: &'static str,
    pub supports_color: bool,
    pub supports_speed: bool,
    pub direction: Option<DirectionKind>,
    /// Effects `17`, `18`, and `19` (`noRGB`) lock `mode_flag` to `0` (custom RGB only).
    pub no_rgb: bool,
    pub requires_per_key_rgb: bool,
    pub requires_decorative_lighting: bool,
}

/// Catalog entry for a side LED effect (`0..=4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SideEffectInfo {
    pub id: u8,
    pub enum_name: &'static str,
    pub i18n_key: &'static str,
    pub english_name: &'static str,
    pub supports_color: bool,
    pub supports_speed: bool,
}

/// Catalog entry for a 22-byte decorative preset shape (`0..=7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ShapeInfo {
    pub id: u8,
    pub i18n_key: &'static str,
    pub english_name: &'static str,
}

const fn main_effect(
    id: u8,
    enum_name: &'static str,
    i18n_key: &'static str,
    english_name: &'static str,
    supports_color: bool,
    supports_speed: bool,
    direction: Option<DirectionKind>,
) -> MainEffectInfo {
    MainEffectInfo {
        id,
        enum_name,
        i18n_key,
        english_name,
        supports_color,
        supports_speed,
        direction,
        no_rgb: false,
        requires_per_key_rgb: false,
        requires_decorative_lighting: false,
    }
}

/// Complete Air75 V3 main backlight effect catalog (`1..=22`).
pub const MAIN_EFFECTS: [MainEffectInfo; 22] = [
    main_effect(
        1,
        "SPECTRUM_MODE",
        "ColorPage.LM_Spectrum",
        "Ray",
        true,
        true,
        None,
    ),
    main_effect(
        2,
        "GRADIENT_MODE",
        "ColorPage.LM_Staircase",
        "Stair",
        true,
        false,
        None,
    ),
    main_effect(
        3,
        "STATIC_MODE",
        "ColorPage.LM_Static",
        "Static",
        true,
        false,
        None,
    ),
    main_effect(
        4,
        "BREATHE_MODE",
        "ColorPage.LM_Breathing",
        "Breath",
        true,
        true,
        None,
    ),
    main_effect(
        5,
        "FLOWER_MODE",
        "ColorPage.LM_HundredFlowers",
        "Flower",
        true,
        true,
        None,
    ),
    main_effect(
        6,
        "WAVE_MODE",
        "ColorPage.LM_Wave",
        "Wave",
        true,
        true,
        Some(DirectionKind::Horizontal),
    ),
    main_effect(
        7,
        "WAVE_UPR_MODE",
        "ColorPage.LM_UpAndDownWave",
        "Ripple",
        true,
        true,
        Some(DirectionKind::Vertical),
    ),
    main_effect(
        8,
        "FOUNTAIN_MODE",
        "ColorPage.LM_Fountain",
        "Spout",
        true,
        true,
        Some(DirectionKind::Horizontal),
    ),
    main_effect(
        9,
        "GLISTEN_MODE",
        "ColorPage.LM_Galaxy",
        "Galaxy",
        true,
        true,
        None,
    ),
    main_effect(
        10,
        "VORTEX_MODE",
        "ColorPage.LM_Rotation",
        "Rotation",
        true,
        true,
        Some(DirectionKind::Vertical),
    ),
    main_effect(
        11,
        "RIPPLE_MODE",
        "ColorPage.LM_Ripple",
        "Ripple",
        true,
        true,
        None,
    ),
    main_effect(
        12,
        "SINGLE_MODE",
        "ColorPage.LM_SinglePoint",
        "Point",
        true,
        true,
        None,
    ),
    main_effect(
        13,
        "CELL_MODE",
        "ColorPage.LM_Grid",
        "Grid",
        true,
        true,
        None,
    ),
    main_effect(
        14,
        "ACROSS_MODE",
        "ColorPage.LM_FlowingLight",
        "Time",
        true,
        true,
        None,
    ),
    main_effect(
        15,
        "RAIN_MODE",
        "ColorPage.LM_FallingRain",
        "Rain",
        true,
        true,
        None,
    ),
    main_effect(
        16,
        "WAVE_BAR_MODE",
        "ColorPage.LM_WaveBand",
        "Ribbon",
        false,
        true,
        None,
    ),
    MainEffectInfo {
        no_rgb: true,
        ..main_effect(
            17,
            "GAMING_MODE",
            "ColorPage.LM_Gaming",
            "Gaming",
            true,
            true,
            None,
        )
    },
    MainEffectInfo {
        no_rgb: true,
        ..main_effect(
            18,
            "IDENTIFY_MODE",
            "ColorPage.LM_Identify",
            "Identify",
            true,
            true,
            None,
        )
    },
    MainEffectInfo {
        no_rgb: true,
        ..main_effect(
            19,
            "WINDMILL_MODE",
            "ColorPage.LM_Windmill",
            "Windmill",
            true,
            true,
            None,
        )
    },
    main_effect(
        20,
        "DIAGONAL_MODE",
        "ColorPage.LM_Diagonal",
        "Diagonal",
        false,
        true,
        None,
    ),
    MainEffectInfo {
        requires_per_key_rgb: true,
        ..main_effect(
            EFFECT_ID_SIGNAL_CUSTOM,
            "SIGNAL_CUSTOM_MODE",
            "ColorPage.LM_Custom",
            "Custom",
            false,
            false,
            None,
        )
    },
    MainEffectInfo {
        requires_decorative_lighting: true,
        ..main_effect(
            EFFECT_ID_PRESET_SHAPE,
            "PRESET_SHAPE_MODE",
            "ColorPage.LM_PresetShape",
            "Shape",
            true,
            true,
            None,
        )
    },
];

/// Complete Air75 V3 side lighting effect catalog (`0..=4`).
pub const SIDE_EFFECTS: [SideEffectInfo; 5] = [
    SideEffectInfo {
        id: 0,
        enum_name: "ACROSS_MODE",
        i18n_key: "ColorPage.LM_FlowingLight",
        english_name: "Time",
        supports_color: true,
        supports_speed: true,
    },
    SideEffectInfo {
        id: 1,
        enum_name: "RAINBOW_MODE",
        i18n_key: "ColorPage.LM_Neon",
        english_name: "Neon",
        supports_color: false,
        supports_speed: true,
    },
    SideEffectInfo {
        id: 2,
        enum_name: "STATIC_MODE",
        i18n_key: "ColorPage.LM_Static",
        english_name: "Static",
        supports_color: true,
        supports_speed: false,
    },
    SideEffectInfo {
        id: 3,
        enum_name: "BREATHE_MODE",
        i18n_key: "ColorPage.LM_Breathe",
        english_name: "Breathe",
        supports_color: true,
        supports_speed: false,
    },
    SideEffectInfo {
        id: 4,
        enum_name: "RHYTHM",
        i18n_key: "ColorPage.LM_Rhythm",
        english_name: "Rhythm",
        supports_color: true,
        supports_speed: false,
    },
];

/// Complete Air75 V3 22-byte decorative preset shape catalog (`0..=7`).
pub const SHAPES: [ShapeInfo; 8] = [
    ShapeInfo {
        id: 0,
        i18n_key: "ColorPage.PresetShapeHeart",
        english_name: "Heart",
    },
    ShapeInfo {
        id: 1,
        i18n_key: "ColorPage.PresetShapeSmiley",
        english_name: "Smiley",
    },
    ShapeInfo {
        id: 2,
        i18n_key: "ColorPage.PresetShapeCryingFace",
        english_name: "Crying Face",
    },
    ShapeInfo {
        id: 3,
        i18n_key: "ColorPage.PresetShapeButterfly",
        english_name: "Butterfly",
    },
    ShapeInfo {
        id: 4,
        i18n_key: "ColorPage.PresetShapeCrescentMoon",
        english_name: "Crescent Moon",
    },
    ShapeInfo {
        id: 5,
        i18n_key: "ColorPage.PresetShapeRightArrow",
        english_name: "Right Arrow",
    },
    ShapeInfo {
        id: 6,
        i18n_key: "ColorPage.PresetShapeLeftArrow",
        english_name: "Left Arrow",
    },
    ShapeInfo {
        id: 7,
        i18n_key: "ColorPage.PresetShapeFourLeafClover",
        english_name: "Four-leaf Clover",
    },
];

/// Look up a main lighting effect by numeric ID (`1..=22`).
pub fn find_main_effect_by_id(id: u8) -> Option<&'static MainEffectInfo> {
    MAIN_EFFECTS.iter().find(|entry| entry.id == id)
}

/// Look up a main lighting effect by numeric ID string, enum name, i18n suffix, or English name.
pub fn find_main_effect(name_or_id: &str) -> Option<&'static MainEffectInfo> {
    let trimmed = name_or_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<u8>() {
        return find_main_effect_by_id(id);
    }
    let norm = normalize_ident(trimmed);
    if norm == "ripple" {
        return find_main_effect_by_id(11);
    }
    MAIN_EFFECTS.iter().find(|entry| {
        main_effect_aliases(entry)
            .into_iter()
            .any(|alias| normalize_ident(alias) == norm)
    })
}

fn main_effect_aliases(entry: &MainEffectInfo) -> [&'static str; 7] {
    let stripped_enum = entry
        .enum_name
        .strip_suffix("_MODE")
        .unwrap_or(entry.enum_name);
    let i18n_suffix = entry
        .i18n_key
        .strip_prefix("ColorPage.")
        .unwrap_or(entry.i18n_key);
    let lm_stripped = i18n_suffix.strip_prefix("LM_").unwrap_or(i18n_suffix);
    let extra = match entry.id {
        7 => "upanddown",
        21 => "perkey",
        22 => "presetshape",
        _ => entry.english_name,
    };
    [
        entry.enum_name,
        stripped_enum,
        entry.i18n_key,
        i18n_suffix,
        lm_stripped,
        entry.english_name,
        extra,
    ]
}

/// Look up a side lighting effect by numeric ID (`0..=4`).
pub fn find_side_effect_by_id(id: u8) -> Option<&'static SideEffectInfo> {
    SIDE_EFFECTS.iter().find(|entry| entry.id == id)
}

/// Look up a side lighting effect by numeric ID string, enum name, i18n suffix, or English name.
pub fn find_side_effect(name_or_id: &str) -> Option<&'static SideEffectInfo> {
    let trimmed = name_or_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<u8>() {
        return find_side_effect_by_id(id);
    }
    let norm = normalize_ident(trimmed);
    SIDE_EFFECTS.iter().find(|entry| {
        let stripped_enum = entry
            .enum_name
            .strip_suffix("_MODE")
            .unwrap_or(entry.enum_name);
        let i18n_suffix = entry
            .i18n_key
            .strip_prefix("ColorPage.")
            .unwrap_or(entry.i18n_key);
        let lm_stripped = i18n_suffix.strip_prefix("LM_").unwrap_or(i18n_suffix);
        [
            entry.enum_name,
            stripped_enum,
            entry.i18n_key,
            i18n_suffix,
            lm_stripped,
            entry.english_name,
        ]
        .into_iter()
        .any(|alias| normalize_ident(alias) == norm)
    })
}

/// Look up a decorative preset shape by numeric ID (`0..=7`).
pub fn find_shape_by_id(id: u8) -> Option<&'static ShapeInfo> {
    SHAPES.iter().find(|entry| entry.id == id)
}

/// Look up a decorative preset shape by numeric ID string, English name, or i18n key.
pub fn find_shape(name_or_id: &str) -> Option<&'static ShapeInfo> {
    let trimmed = name_or_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(id) = trimmed.parse::<u8>() {
        return find_shape_by_id(id);
    }
    let norm = normalize_ident(trimmed);
    SHAPES.iter().find(|entry| {
        let i18n_suffix = entry
            .i18n_key
            .strip_prefix("ColorPage.")
            .unwrap_or(entry.i18n_key);
        let preset_stripped = i18n_suffix
            .strip_prefix("PresetShape")
            .unwrap_or(i18n_suffix);
        [
            entry.english_name,
            entry.i18n_key,
            i18n_suffix,
            preset_stripped,
        ]
        .into_iter()
        .any(|alias| normalize_ident(alias) == norm)
    })
}

fn normalize_ident(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '_' | '-' | '.'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Parse `#RRGGBB` or `RRGGBB` hex string into `[R, G, B]`.
pub fn parse_hex_rgb(input: &str) -> Result<[u8; 3]> {
    let trimmed = input.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.is_ascii() {
        return Err(Error::Validation(format!(
            "invalid RGB color '{input}': expected '#RRGGBB'"
        )));
    }
    let (Some(r_hex), Some(g_hex), Some(b_hex)) = (hex.get(0..2), hex.get(2..4), hex.get(4..6))
    else {
        return Err(Error::Validation(format!(
            "invalid RGB color '{input}': expected '#RRGGBB'"
        )));
    };
    let r = u8::from_str_radix(r_hex, 16)
        .map_err(|_| Error::Validation(format!("invalid red hex in '{input}'")))?;
    let g = u8::from_str_radix(g_hex, 16)
        .map_err(|_| Error::Validation(format!("invalid green hex in '{input}'")))?;
    let b = u8::from_str_radix(b_hex, 16)
        .map_err(|_| Error::Validation(format!("invalid blue hex in '{input}'")))?;
    Ok([r, g, b])
}

/// Format `[R, G, B]` as lowercase `#rrggbb`.
pub fn format_hex_rgb(rgb: [u8; 3]) -> String {
    let [r, g, b] = rgb;
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Validate brightness within `0..=100`.
pub fn validate_brightness(brightness: u8) -> Result<u8> {
    if brightness > MAX_BRIGHTNESS {
        return Err(Error::Validation(format!(
            "brightness {brightness} out of range (expected 0..={MAX_BRIGHTNESS})"
        )));
    }
    Ok(brightness)
}

/// Convert UI speed (`0..=4`, `4` = fastest) to inverted S4 wire speed (`|v - 4|`, `0` = fastest).
pub fn ui_speed_to_raw(ui_speed: u8) -> Result<u8> {
    if ui_speed > MAX_SPEED {
        return Err(Error::Validation(format!(
            "UI speed {ui_speed} out of range (expected 0..={MAX_SPEED})"
        )));
    }
    Ok(MAX_SPEED - ui_speed)
}

/// Convert S4 wire speed (`0..=4`, `0` = fastest) to UI speed (`|v - 4|`, `4` = fastest).
pub fn raw_speed_to_ui(raw_speed: u8) -> Result<u8> {
    if raw_speed > MAX_SPEED {
        return Err(Error::Validation(format!(
            "raw speed {raw_speed} out of range (expected 0..={MAX_SPEED})"
        )));
    }
    Ok(MAX_SPEED - raw_speed)
}

/// Convert raw speed byte to UI speed, clamping out-of-range hardware values to `0..=4`.
pub const fn raw_speed_to_ui_clamped(raw_speed: u8) -> u8 {
    let clamped = if raw_speed > MAX_SPEED {
        MAX_SPEED
    } else {
        raw_speed
    };
    MAX_SPEED - clamped
}

/// Validate main lighting direction (`0` = `↓`/`→`, `1` = `↑`/`←`).
pub fn validate_direction(direction: u8) -> Result<u8> {
    if direction > 1 {
        return Err(Error::Validation(format!(
            "direction {direction} invalid (expected 0 or 1)"
        )));
    }
    Ok(direction)
}

/// Parse a string direction (`"0"`, `"1"`, `"up"`, `"down"`, `"left"`, `"right"`, arrows).
pub fn parse_direction(input: &str) -> Result<u8> {
    match input.trim().to_ascii_lowercase().as_str() {
        "0" | "down" | "right" | "↓" | "→" => Ok(0),
        "1" | "up" | "left" | "↑" | "←" => Ok(1),
        _ => Err(Error::Validation(format!(
            "invalid direction '{input}': expected 0/1, up/down, or left/right"
        ))),
    }
}

/// Validate `mode_flag` / `is_rgb` byte (`0 = Custom RGB`, `1 = Rainbow`).
pub fn validate_mode_flag(mode_flag: u8) -> Result<u8> {
    if mode_flag > 1 {
        return Err(Error::Validation(format!(
            "mode_flag {mode_flag} invalid (expected 0 for Custom RGB or 1 for Rainbow)"
        )));
    }
    Ok(mode_flag)
}

/// Convert boolean `is_rgb` (`false = Custom RGB`, `true = Rainbow`) to wire `mode_flag`.
pub const fn is_rgb_to_mode_flag(is_rgb: bool) -> u8 {
    if is_rgb { 1 } else { 0 }
}

/// Convert wire `mode_flag` (`0 | 1`) to boolean `is_rgb`.
pub fn mode_flag_to_is_rgb(mode_flag: u8) -> Result<bool> {
    Ok(validate_mode_flag(mode_flag)? != 0)
}

/// Validate preset shape ID (`0..=7`).
pub fn validate_shape_id(shape_id: u8) -> Result<u8> {
    if shape_id > MAX_SHAPE_ID {
        return Err(Error::Validation(format!(
            "shape {shape_id} out of range (expected 0..={MAX_SHAPE_ID})"
        )));
    }
    Ok(shape_id)
}

/// Validate user-supplied lighting palette slot (`0..=7`).
pub fn validate_palette(palette: u8) -> Result<u8> {
    if palette > MAX_PALETTE {
        return Err(Error::Validation(format!(
            "palette {palette} out of range (expected 0..={MAX_PALETTE})"
        )));
    }
    Ok(palette)
}

/// Wire schema variant for `GetLightState` (`0xD5`) / `SetLightState` (`0xD6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightSchema {
    /// 17-byte schema used on firmware `<= 1.0.16.6`.
    Legacy17,
    /// 22-byte schema used on firmware `>= 1.0.17.6` (including `2.0.0.7`).
    Extended22,
}

impl LightSchema {
    /// Exact byte length of this lighting state schema (`17` or `22`).
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Legacy17 => LIGHT_STATE_17_LEN,
            Self::Extended22 => LIGHT_STATE_22_LEN,
        }
    }

    /// Resolve [`LightSchema`] from capability `light_state_len` (`17` or `22`).
    pub fn from_byte_len(len: u8) -> Result<Self> {
        match usize::from(len) {
            LIGHT_STATE_17_LEN => Ok(Self::Legacy17),
            LIGHT_STATE_22_LEN => Ok(Self::Extended22),
            _ => Err(Error::Protocol(format!(
                "unsupported GetLightState schema length {len} (expected 17 or 22)"
            ))),
        }
    }
}

/// Main backlight channel bytes (`0..9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainLightState {
    pub effect: u8,
    pub brightness: u8,
    pub raw_speed: u8,
    pub direction: u8,
    pub mode_flag: u8,
    pub palette: u8,
    pub rgb: [u8; 3],
}

impl MainLightState {
    /// Decoded UI speed (`0..=4`), inverted from `raw_speed`.
    pub const fn ui_speed(self) -> u8 {
        raw_speed_to_ui_clamped(self.raw_speed)
    }

    /// Whether Rainbow / multi-color cycling is enabled (`mode_flag != 0`).
    pub const fn is_rgb(self) -> bool {
        self.mode_flag != 0
    }
}

/// Side lighting channel bytes (`9..17`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideLightState {
    pub effect: u8,
    pub brightness: u8,
    pub raw_speed: u8,
    pub mode_flag: u8,
    pub palette: u8,
    pub rgb: [u8; 3],
}

impl SideLightState {
    /// Decoded UI speed (`0..=4`), inverted from `raw_speed`.
    pub const fn ui_speed(self) -> u8 {
        raw_speed_to_ui_clamped(self.raw_speed)
    }

    /// Whether Rainbow / multi-color cycling is enabled (`mode_flag != 0`).
    pub const fn is_rgb(self) -> bool {
        self.mode_flag != 0
    }
}

/// Decorative shape channel bytes (`17..22`, `Extended22` only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeLightState {
    pub shape: u8,
    pub raw_shape_byte: u8,
    pub rgb: [u8; 3],
    pub raw_speed: u8,
}

impl ShapeLightState {
    /// Decoded UI shape speed (`0..=4`), inverted from `raw_speed`.
    pub const fn ui_speed(self) -> u8 {
        raw_speed_to_ui_clamped(self.raw_speed)
    }
}

/// Parsed `GetLightState` (`0xD5`) state (`17`-byte or `22`-byte schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LightState {
    pub schema: LightSchema,
    pub main: MainLightState,
    pub side: SideLightState,
    pub shape: Option<ShapeLightState>,
}

/// Parse `GetLightState` (`0xD5`) bytes, inferring `17`-byte vs `22`-byte schema from length.
pub fn parse_light_state(data: &[u8]) -> Result<LightState> {
    let schema = if data.len() >= LIGHT_STATE_22_LEN {
        LightSchema::Extended22
    } else if data.len() >= LIGHT_STATE_17_LEN {
        LightSchema::Legacy17
    } else {
        return Err(Error::Protocol(format!(
            "GetLightState reply too short: {} bytes (need at least {LIGHT_STATE_17_LEN})",
            data.len()
        )));
    };
    parse_light_state_for_schema(data, schema)
}

/// Parse `GetLightState` (`0xD5`) bytes enforcing an expected [`LightSchema`].
pub fn parse_light_state_for_schema(data: &[u8], schema: LightSchema) -> Result<LightState> {
    let required = schema.byte_len();
    let Some(slice) = data.get(..required) else {
        return Err(Error::Protocol(format!(
            "GetLightState reply too short for {:?}: {} bytes (expected {required})",
            schema,
            data.len()
        )));
    };
    let [
        main_eff,
        main_bright,
        main_spd,
        main_dir,
        main_flag,
        main_pal,
        main_red,
        main_green,
        main_blue,
        side_eff,
        side_bright,
        side_spd,
        side_flag,
        side_pal,
        side_red,
        side_green,
        side_blue,
        tail @ ..,
    ] = slice
    else {
        return Err(Error::Protocol(
            "GetLightState slice length invariant failed".to_owned(),
        ));
    };

    let shape = match (schema, tail) {
        (LightSchema::Legacy17, []) => None,
        (LightSchema::Extended22, [shape_raw, shape_red, shape_green, shape_blue, shape_speed]) => {
            Some(ShapeLightState {
                shape: *shape_raw & 0x07,
                raw_shape_byte: *shape_raw,
                rgb: [*shape_red, *shape_green, *shape_blue],
                raw_speed: *shape_speed,
            })
        }
        _ => {
            return Err(Error::Protocol(format!(
                "GetLightState tail length {} mismatch for {schema:?}",
                tail.len()
            )));
        }
    };

    Ok(LightState {
        schema,
        main: MainLightState {
            effect: *main_eff,
            brightness: *main_bright,
            raw_speed: *main_spd,
            direction: *main_dir,
            mode_flag: *main_flag,
            palette: *main_pal,
            rgb: [*main_red, *main_green, *main_blue],
        },
        side: SideLightState {
            effect: *side_eff,
            brightness: *side_bright,
            raw_speed: *side_spd,
            mode_flag: *side_flag,
            palette: *side_pal,
            rgb: [*side_red, *side_green, *side_blue],
        },
        shape,
    })
}

/// Validate and encode a [`LightState`] into `17` or `22` wire bytes for `0xD6`.
pub fn encode_light_state(state: &LightState) -> Result<Vec<u8>> {
    let _ = validate_brightness(state.main.brightness)?;
    let _ = raw_speed_to_ui(state.main.raw_speed)?;
    let _ = validate_direction(state.main.direction)?;
    let _ = validate_mode_flag(state.main.mode_flag)?;

    let _ = validate_brightness(state.side.brightness)?;
    let _ = raw_speed_to_ui(state.side.raw_speed)?;
    let _ = validate_mode_flag(state.side.mode_flag)?;

    let mut out = Vec::with_capacity(state.schema.byte_len());
    out.extend_from_slice(&[
        state.main.effect,
        state.main.brightness,
        state.main.raw_speed,
        state.main.direction,
        state.main.mode_flag,
        state.main.palette,
        state.main.rgb[0],
        state.main.rgb[1],
        state.main.rgb[2],
        state.side.effect,
        state.side.brightness,
        state.side.raw_speed,
        state.side.mode_flag,
        state.side.palette,
        state.side.rgb[0],
        state.side.rgb[1],
        state.side.rgb[2],
    ]);

    match (state.schema, state.shape) {
        (LightSchema::Legacy17, None) => Ok(out),
        (LightSchema::Legacy17, Some(_)) => Err(Error::Validation(
            "cannot encode shape lighting into 17-byte legacy schema".to_owned(),
        )),
        (LightSchema::Extended22, Some(shape)) => {
            let valid_shape = validate_shape_id(shape.shape)?;
            let _ = raw_speed_to_ui(shape.raw_speed)?;
            let encoded_shape_byte = (shape.raw_shape_byte & 0xF8) | valid_shape;
            out.extend_from_slice(&[
                encoded_shape_byte,
                shape.rgb[0],
                shape.rgb[1],
                shape.rgb[2],
                shape.raw_speed,
            ]);
            Ok(out)
        }
        (LightSchema::Extended22, None) => Err(Error::Validation(
            "22-byte lighting schema requires shape lighting fields".to_owned(),
        )),
    }
}

/// Coalesced `0xD6` (`SetLightState`) write segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightWriteSegment {
    pub offset: u16,
    pub data: Vec<u8>,
}

/// Coalesce contiguous `(offset, bytes)` segments (matching `drive.nuphy.io` `mergeConsecutiveSegments`).
pub fn coalesce_light_segments(segments: &[(u16, &[u8])]) -> Result<Vec<LightWriteSegment>> {
    let mut non_empty: Vec<(u16, &[u8])> = segments
        .iter()
        .copied()
        .filter(|(_, bytes)| !bytes.is_empty())
        .collect();
    non_empty.sort_by_key(|(offset, _)| *offset);

    let mut merged: Vec<LightWriteSegment> = Vec::new();
    for (offset, bytes) in non_empty {
        if let Some(last) = merged.last_mut() {
            let last_len = u16::try_from(last.data.len())
                .map_err(|_| Error::Validation("lighting segment length exceeds u16".to_owned()))?;
            let last_end = last
                .offset
                .checked_add(last_len)
                .ok_or_else(|| Error::Validation("lighting segment offset overflow".to_owned()))?;
            if offset < last_end {
                return Err(Error::Validation(format!(
                    "overlapping lighting write segments at offset {offset} (prev ends at {last_end})"
                )));
            }
            if offset == last_end {
                last.data.extend_from_slice(bytes);
                continue;
            }
        }
        merged.push(LightWriteSegment {
            offset,
            data: bytes.to_vec(),
        });
    }
    Ok(merged)
}

/// Logical field spans in `0xD5`/`0xD6` (`catalogs.md` §5.4) so RGB triplets stay intact.
const FIELD_SPANS_17: [(usize, usize); 13] = [
    (0, 1),   // main.effect
    (1, 2),   // main.brightness
    (2, 3),   // main.speed
    (3, 4),   // main.direction
    (4, 5),   // main.mode_flag
    (5, 6),   // main.palette
    (6, 9),   // main.rgb
    (9, 10),  // side.effect
    (10, 11), // side.brightness
    (11, 12), // side.speed
    (12, 13), // side.mode_flag
    (13, 14), // side.palette
    (14, 17), // side.rgb
];

const FIELD_SPANS_22_TAIL: [(usize, usize); 3] = [
    (17, 18), // shape
    (18, 21), // shape_color
    (21, 22), // shape_speed
];

/// Compute minimal coalesced `0xD6` write segments between `before` and `after` buffers.
pub fn diff_light_state_segments(before: &[u8], after: &[u8]) -> Result<Vec<LightWriteSegment>> {
    if before.len() != after.len() {
        return Err(Error::Validation(format!(
            "lighting state length mismatch: before={}, after={}",
            before.len(),
            after.len()
        )));
    }
    if before.len() != LIGHT_STATE_17_LEN && before.len() != LIGHT_STATE_22_LEN {
        return Err(Error::Validation(format!(
            "unsupported lighting state length {} (expected 17 or 22)",
            before.len()
        )));
    }

    let mut raw_segments: Vec<(u16, &[u8])> = Vec::new();
    let spans = FIELD_SPANS_17
        .iter()
        .chain(if before.len() == LIGHT_STATE_22_LEN {
            FIELD_SPANS_22_TAIL.iter()
        } else {
            [].iter()
        });

    for &(start, end) in spans {
        if let (Some(b_slice), Some(a_slice)) = (before.get(start..end), after.get(start..end))
            && b_slice != a_slice
        {
            let offset = u16::try_from(start)
                .map_err(|_| Error::Validation("field offset exceeds u16".to_owned()))?;
            raw_segments.push((offset, a_slice));
        }
    }

    coalesce_light_segments(&raw_segments)
}

/// Exact `createLightMapping(rows, cols, skipPos, skipSize)` algorithm from `drive.nuphy.io` (`86736.js`).
///
/// For Air75 V3 (`rows=6, cols=16, skip_pos=14, skip_size=3`), returns a `107`-element table
/// mapping `uiPos` (`0..=106`) to `Option<led_idx>` (`0..=103`):
/// - `uiPos 0..=14` -> `Some(0..=14)`
/// - `uiPos 15` (`KNOB_CCW`) -> `Some(83)`
/// - `uiPos 16` (`KNOB_PRESS`) -> `Some(83)`
/// - `uiPos 17` (`KNOB_CW`) -> `None`
/// - `uiPos 18..=85` -> `Some(15..=82)`
/// - `uiPos 86` -> `None`
/// - `uiPos 87..=106` (side LEDs `0..20`) -> `Some(84..=103)`
pub fn create_light_mapping(
    rows: usize,
    cols: usize,
    skip_pos: usize,
    skip_size: usize,
) -> Vec<Option<u8>> {
    let matrix_cells = rows.saturating_mul(cols);
    let key_light = if matrix_cells >= UNUSED_MATRIX_INDICES.len() {
        matrix_cells - UNUSED_MATRIX_INDICES.len()
    } else {
        PER_KEY_KEY_LED_COUNT
    };
    let total = key_light + PER_KEY_SIDE_LED_COUNT;
    let mut table = vec![None; total + skip_size];

    for led in 0..total {
        let ui_pos = if led > skip_pos { led + skip_size } else { led };
        if let (Some(slot), Ok(led_u8)) = (table.get_mut(ui_pos), u8::try_from(led)) {
            *slot = Some(led_u8);
        }
    }

    let knob_led = key_light.saturating_sub(1);
    if let Some(slot) = table.get_mut(knob_led + skip_size) {
        *slot = None;
    }
    if let Ok(knob_u8) = u8::try_from(knob_led) {
        if let Some(slot) = table.get_mut(15) {
            *slot = Some(knob_u8);
        }
        if let Some(slot) = table.get_mut(16) {
            *slot = Some(knob_u8);
        }
    }

    table
}

/// Map a matrix index (`0..=97`) to physical `led_idx` (`0..=83`), or `None` for gaps/`KNOB_CW`.
pub fn matrix_index_to_led(matrix_idx: usize) -> Result<Option<u8>> {
    if matrix_idx >= MATRIX_ENTRY_COUNT {
        return Err(Error::Validation(format!(
            "matrix index {matrix_idx} out of range (expected 0..={})",
            MATRIX_ENTRY_COUNT - 1
        )));
    }
    if UNUSED_MATRIX_INDICES.contains(&matrix_idx) || matrix_idx == KNOB_CW_MATRIX_IDX {
        return Ok(None);
    }
    if matrix_idx == KNOB_PRESS_MATRIX_IDX || matrix_idx == KNOB_CCW_MATRIX_IDX {
        return Ok(Some(KNOB_SHARED_LED_IDX));
    }

    let mapping = create_light_mapping(MATRIX_ROWS, MATRIX_COLS, 14, 3);
    let ui_pos = matrix_idx_to_ui_pos(matrix_idx).ok_or_else(|| {
        Error::Validation(format!("matrix index {matrix_idx} has no UI position"))
    })?;
    Ok(mapping.get(ui_pos).copied().flatten())
}

fn matrix_idx_to_ui_pos(matrix_idx: usize) -> Option<usize> {
    if matrix_idx <= 14 {
        return Some(matrix_idx);
    }
    if matrix_idx == KNOB_CCW_MATRIX_IDX {
        return Some(15);
    }
    if matrix_idx == KNOB_PRESS_MATRIX_IDX {
        return Some(16);
    }
    if matrix_idx == KNOB_CW_MATRIX_IDX {
        return Some(17);
    }
    if matrix_idx >= MATRIX_CELLS || UNUSED_MATRIX_INDICES.contains(&matrix_idx) {
        return None;
    }

    let skipped_before = UNUSED_MATRIX_INDICES
        .iter()
        .filter(|&&gap| gap < matrix_idx)
        .count()
        + usize::from(matrix_idx > KNOB_PRESS_MATRIX_IDX);
    // Active cells in 16..96 start at uiPos 18 (15 + 3 knob UI positions = 18).
    Some(matrix_idx + 3 - skipped_before)
}

/// Map physical `(row, col)` (`row in 0..6, col in 0..16`) to `led_idx` (`0..=83`) or `None`.
pub fn row_col_to_led(row: u8, col: u8) -> Result<Option<u8>> {
    if usize::from(row) >= MATRIX_ROWS || usize::from(col) >= MATRIX_COLS {
        return Err(Error::Validation(format!(
            "matrix coordinate ({row}, {col}) out of bounds (expected row 0..{MATRIX_ROWS}, col 0..{MATRIX_COLS})"
        )));
    }
    let idx = usize::from(row) * MATRIX_COLS + usize::from(col);
    matrix_index_to_led(idx)
}

/// Map a side LED index (`0..=19`) to global `led_idx` (`84..=103`).
pub fn side_led_to_led(side_idx: u8) -> Result<u8> {
    if usize::from(side_idx) >= PER_KEY_SIDE_LED_COUNT {
        return Err(Error::Validation(format!(
            "side LED index {side_idx} out of range (expected 0..={})",
            PER_KEY_SIDE_LED_COUNT - 1
        )));
    }
    let mapping = create_light_mapping(MATRIX_ROWS, MATRIX_COLS, 14, 3);
    let ui_pos = 87 + usize::from(side_idx);
    mapping
        .get(ui_pos)
        .copied()
        .flatten()
        .ok_or_else(|| Error::Validation(format!("side LED {side_idx} missing in mapping")))
}

/// Resolve a human key name, `KNOB_*`, `SIDE_<0..19>`, or `LED_<0..103>` to a writable `led_idx`.
///
/// Consults [`crate::protocol::keymap::position_by_name`] first for parity with
/// `nuphy://reference/positions`, then falls back to per-key-only aliases.
/// Fails closed with `Error::Validation` for `KNOB_CW` / unused gaps (no addressable physical LED)
/// and unknown key names.
pub fn key_name_to_led(name: &str) -> Result<u8> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation("key name cannot be empty".to_owned()));
    }
    let upper = trimmed.to_ascii_uppercase();

    if upper == "KNOB_CW" || upper == "KC_VOL_UP" || upper == "VOL_UP" || upper == "VOLU" {
        return Err(Error::Validation(format!(
            "key '{name}' (KNOB_CW) has no addressable physical LED"
        )));
    }
    if let Some(side_led) = parse_prefixed_side_led(&upper)? {
        return Ok(side_led);
    }
    if let Some(direct_led) = parse_prefixed_direct_led(&upper)? {
        return Ok(direct_led);
    }

    if let Some(pos) = crate::protocol::keymap::position_by_name(trimmed) {
        return pos.led_idx.ok_or_else(|| {
            Error::Validation(format!(
                "key '{name}' ({}) has no addressable physical LED",
                pos.name
            ))
        });
    }

    if let Some(matrix_idx) = lookup_matrix_idx_by_name(&upper) {
        return matrix_index_to_led(matrix_idx)?.ok_or_else(|| {
            Error::Validation(format!("key '{name}' has no addressable physical LED"))
        });
    }

    Err(Error::Validation(format!(
        "unknown key name '{name}' for Air75 V3 per-key RGB"
    )))
}

fn parse_prefixed_side_led(upper: &str) -> Result<Option<u8>> {
    let suffix = upper
        .strip_prefix("SIDE_LED_")
        .or_else(|| upper.strip_prefix("SIDE_"))
        .or_else(|| upper.strip_prefix("SIDE"));
    let Some(rest) = suffix else {
        return Ok(None);
    };
    if rest.is_empty() || !rest.chars().all(|ch| ch.is_ascii_digit()) {
        return Ok(None);
    }
    let side_idx: u8 = rest
        .parse()
        .map_err(|_| Error::Validation(format!("invalid side LED index '{upper}'")))?;
    side_led_to_led(side_idx).map(Some)
}

fn parse_prefixed_direct_led(upper: &str) -> Result<Option<u8>> {
    let suffix = upper
        .strip_prefix("LED_")
        .or_else(|| upper.strip_prefix("LED:"))
        .or_else(|| upper.strip_prefix("LED"));
    let Some(rest) = suffix else {
        return Ok(None);
    };
    if rest.is_empty() || !rest.chars().all(|ch| ch.is_ascii_digit()) {
        return Ok(None);
    }
    let led_idx: u8 = rest
        .parse()
        .map_err(|_| Error::Validation(format!("invalid LED index '{upper}'")))?;
    if usize::from(led_idx) >= PER_KEY_LED_COUNT {
        return Err(Error::Validation(format!(
            "LED index {led_idx} out of range (expected 0..={})",
            PER_KEY_LED_COUNT - 1
        )));
    }
    Ok(Some(led_idx))
}

const KEY_NAME_TABLE: &[(&[&str], usize)] = &[
    (&["KC_ESC", "KC_ESCAPE", "ESC", "ESCAPE"], 0),
    (&["KC_F1", "F1"], 1),
    (&["KC_F2", "F2"], 2),
    (&["KC_F3", "F3"], 3),
    (&["KC_F4", "F4"], 4),
    (&["KC_F5", "F5"], 5),
    (&["KC_F6", "F6"], 6),
    (&["KC_F7", "F7"], 7),
    (&["KC_F8", "F8"], 8),
    (&["KC_F9", "F9"], 9),
    (&["KC_F10", "F10"], 10),
    (&["KC_F11", "F11"], 11),
    (&["KC_F12", "F12"], 12),
    (
        &[
            "KC_FN_WIN_AREA_SCREENSHOT",
            "KC_FN_MAC_AREA_SCREENSHOT",
            "SCREENSHOT",
            "PRTSC",
            "PSCR",
            "KC_PSCR",
            "KC_PRINT_SCREEN",
            "PRINT_SCREEN",
        ],
        13,
    ),
    (&["KC_INS", "KC_INSERT", "INS", "INSERT"], 14),
    (
        &[
            "KC_GRV", "KC_GRAVE", "GRV", "GRAVE", "BACKTICK", "TILDE", "`", "~",
        ],
        16,
    ),
    (&["KC_1", "1"], 17),
    (&["KC_2", "2"], 18),
    (&["KC_3", "3"], 19),
    (&["KC_4", "4"], 20),
    (&["KC_5", "5"], 21),
    (&["KC_6", "6"], 22),
    (&["KC_7", "7"], 23),
    (&["KC_8", "8"], 24),
    (&["KC_9", "9"], 25),
    (&["KC_0", "0"], 26),
    (&["KC_MINS", "KC_MINUS", "MINS", "MINUS", "-"], 27),
    (&["KC_EQL", "KC_EQUAL", "EQL", "EQUAL", "="], 28),
    (&["KC_BSPC", "KC_BACKSPACE", "BSPC", "BACKSPACE"], 29),
    (&["KC_PGUP", "KC_PAGE_UP", "PGUP", "PAGE_UP", "PAGEUP"], 31),
    (&["KC_TAB", "TAB"], 32),
    (&["KC_Q", "Q"], 33),
    (&["KC_W", "W"], 34),
    (&["KC_E", "E"], 35),
    (&["KC_R", "R"], 36),
    (&["KC_T", "T"], 37),
    (&["KC_Y", "Y"], 38),
    (&["KC_U", "U"], 39),
    (&["KC_I", "I"], 40),
    (&["KC_O", "O"], 41),
    (&["KC_P", "P"], 42),
    (
        &["KC_LBRC", "KC_LEFT_BRACKET", "LBRC", "LEFT_BRACKET", "["],
        43,
    ),
    (
        &["KC_RBRC", "KC_RIGHT_BRACKET", "RBRC", "RIGHT_BRACKET", "]"],
        44,
    ),
    (&["KC_BSLS", "KC_BACKSLASH", "BSLS", "BACKSLASH", "\\"], 45),
    (
        &["KC_PGDN", "KC_PAGE_DOWN", "PGDN", "PAGE_DOWN", "PAGEDOWN"],
        47,
    ),
    (
        &["KC_CAPS", "KC_CAPS_LOCK", "CAPS", "CAPS_LOCK", "CAPSLOCK"],
        48,
    ),
    (&["KC_A", "A"], 49),
    (&["KC_S", "S"], 50),
    (&["KC_D", "D"], 51),
    (&["KC_F", "F"], 52),
    (&["KC_G", "G"], 53),
    (&["KC_H", "H"], 54),
    (&["KC_J", "J"], 55),
    (&["KC_K", "K"], 56),
    (&["KC_L", "L"], 57),
    (&["KC_SCLN", "KC_SEMICOLON", "SCLN", "SEMICOLON", ";"], 58),
    (&["KC_QUOT", "KC_QUOTE", "QUOT", "QUOTE", "'"], 59),
    (&["KNOB", "KNOB_PRESS", "KC_MUTE", "MUTE"], 60),
    (&["KC_ENT", "KC_ENTER", "ENT", "ENTER", "RETURN"], 61),
    (&["KC_HOME", "HOME"], 63),
    (
        &["KC_LSFT", "KC_LEFT_SHIFT", "LSFT", "LEFT_SHIFT", "LSHIFT"],
        64,
    ),
    (&["KC_Z", "Z"], 66),
    (&["KC_X", "X"], 67),
    (&["KC_C", "C"], 68),
    (&["KC_V", "V"], 69),
    (&["KC_B", "B"], 70),
    (&["KC_N", "N"], 71),
    (&["KC_M", "M"], 72),
    (&["KC_COMM", "KC_COMMA", "COMM", "COMMA", ","], 73),
    (&["KC_DOT", "DOT", "PERIOD", "."], 74),
    (&["KC_SLSH", "KC_SLASH", "SLSH", "SLASH", "/"], 75),
    (
        &["KC_RSFT", "KC_RIGHT_SHIFT", "RSFT", "RIGHT_SHIFT", "RSHIFT"],
        76,
    ),
    (&["KC_UP", "UP"], 78),
    (&["KC_END", "END"], 79),
    (
        &["KC_LCTL", "KC_LEFT_CTRL", "LCTL", "LEFT_CTRL", "LCTRL"],
        80,
    ),
    (
        &[
            "KC_LWIN",
            "KC_LGUI",
            "KC_LCMD",
            "KC_LEFT_GUI",
            "LWIN",
            "LGUI",
            "LCMD",
            "LEFT_GUI",
            "LEFT_WIN",
            "LEFT_CMD",
        ],
        81,
    ),
    (
        &[
            "KC_LOPT",
            "KC_LALT",
            "KC_LEFT_ALT",
            "LOPT",
            "LALT",
            "LEFT_ALT",
            "LEFT_OPT",
        ],
        82,
    ),
    (&["KC_SPC", "KC_SPACE", "SPC", "SPACE", "SPACEBAR"], 86),
    (
        &[
            "KC_ALGR",
            "KC_RALT",
            "KC_ROPT",
            "KC_RIGHT_ALT",
            "ALGR",
            "RALT",
            "ROPT",
            "RIGHT_ALT",
            "RIGHT_OPT",
        ],
        90,
    ),
    (&["KC_FN1", "KC_FN", "FN", "FN1"], 91),
    (
        &["KC_RCTL", "KC_RIGHT_CTRL", "RCTL", "RIGHT_CTRL", "RCTRL"],
        92,
    ),
    (&["KC_LEFT", "LEFT"], 93),
    (&["KC_DOWN", "DOWN"], 94),
    (&["KC_RGHT", "KC_RIGHT", "RGHT", "RIGHT"], 95),
    (&["KNOB_CCW", "KC_VOL_DOWN", "VOL_DOWN", "VOLD"], 96),
];

fn lookup_matrix_idx_by_name(upper: &str) -> Option<usize> {
    KEY_NAME_TABLE
        .iter()
        .find(|(aliases, _)| aliases.contains(&upper))
        .map(|(_, idx)| *idx)
}

/// Parse a `312`-byte `0xD2` (`GetKeyLightColor`) RGB table into `104` `[R, G, B]` entries.
pub fn parse_per_key_rgb_table(data: &[u8]) -> Result<Vec<[u8; 3]>> {
    if data.len() != PER_KEY_RGB_BYTES {
        return Err(Error::Protocol(format!(
            "GetKeyLightColor table length {} invalid (expected {PER_KEY_RGB_BYTES})",
            data.len()
        )));
    }
    let mut out = Vec::with_capacity(PER_KEY_LED_COUNT);
    for chunk in data.chunks_exact(3) {
        if let [r, g, b] = *chunk {
            out.push([r, g, b]);
        }
    }
    Ok(out)
}

/// Encode `104` `[R, G, B]` entries into a `312`-byte `0xD2` RGB table.
pub fn encode_per_key_rgb_table(colors: &[[u8; 3]]) -> Result<Vec<u8>> {
    if colors.len() != PER_KEY_LED_COUNT {
        return Err(Error::Validation(format!(
            "per-key RGB table length {} invalid (expected {PER_KEY_LED_COUNT})",
            colors.len()
        )));
    }
    let mut out = Vec::with_capacity(PER_KEY_RGB_BYTES);
    for &[r, g, b] in colors {
        out.extend_from_slice(&[r, g, b]);
    }
    Ok(out)
}

/// Encode `(led_idx, [R, G, B])` updates into `0xD8` (`SetSignalColor`) payloads of `<= 14` tuples (`<= 56`B).
pub fn encode_signal_color_batches(entries: &[(u8, [u8; 3])]) -> Result<Vec<Vec<u8>>> {
    for &(led_idx, _) in entries {
        if usize::from(led_idx) >= PER_KEY_LED_COUNT {
            return Err(Error::Validation(format!(
                "per-key LED index {led_idx} out of range (expected 0..={})",
                PER_KEY_LED_COUNT - 1
            )));
        }
    }
    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let mut batches = Vec::with_capacity(entries.len().div_ceil(SIGNAL_COLOR_MAX_TUPLES_PER_BATCH));
    for chunk in entries.chunks(SIGNAL_COLOR_MAX_TUPLES_PER_BATCH) {
        let mut payload = Vec::with_capacity(chunk.len() * 4);
        for &(led_idx, [r, g, b]) in chunk {
            payload.extend_from_slice(&[led_idx, r, g, b]);
        }
        batches.push(payload);
    }
    Ok(batches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_and_shape_catalog_lookups_are_case_insensitive_and_complete() {
        assert_eq!(MAIN_EFFECTS.len(), 22);
        assert_eq!(SIDE_EFFECTS.len(), 5);
        assert_eq!(SHAPES.len(), 8);

        let gaming = find_main_effect("gaming");
        assert_eq!(gaming.map(|e| e.id), Some(17));
        assert_eq!(gaming.map(|e| e.no_rgb), Some(true));
        assert_eq!(find_main_effect("IDENTIFY_MODE").map(|e| e.id), Some(18));
        assert_eq!(find_main_effect("19").map(|e| e.no_rgb), Some(true));

        let custom = find_main_effect("signal_custom_mode");
        assert_eq!(custom.map(|e| e.id), Some(21));
        assert_eq!(custom.map(|e| e.requires_per_key_rgb), Some(true));

        let shape_fx = find_main_effect("Shape");
        assert_eq!(shape_fx.map(|e| e.id), Some(22));
        assert_eq!(shape_fx.map(|e| e.requires_decorative_lighting), Some(true));
        assert_eq!(find_main_effect("WAVE_UPR_MODE").map(|e| e.id), Some(7));
        assert_eq!(find_main_effect("ripple").map(|e| e.id), Some(11));

        assert_eq!(find_side_effect("static").map(|e| e.id), Some(2));
        assert_eq!(find_side_effect("RAINBOW_MODE").map(|e| e.id), Some(1));
        assert_eq!(
            find_side_effect("4").map(|e| e.english_name),
            Some("Rhythm")
        );

        assert_eq!(find_shape("heart").map(|s| s.id), Some(0));
        assert_eq!(find_shape("four_leaf_clover").map(|s| s.id), Some(7));
        assert!(find_main_effect("nonexistent").is_none());
        assert!(find_side_effect("5").is_none());
        assert!(find_shape("8").is_none());
    }

    #[test]
    fn parameter_codecs_enforce_bounds_and_speed_inversion() -> Result<()> {
        assert_eq!(parse_hex_rgb("#0044FF")?, [0x00, 0x44, 0xFF]);
        assert_eq!(parse_hex_rgb("400035")?, [0x40, 0x00, 0x35]);
        assert_eq!(format_hex_rgb([0x00, 0x44, 0xFF]), "#0044ff");
        assert!(parse_hex_rgb("#12345").is_err());
        assert!(parse_hex_rgb("#gggggg").is_err());

        assert_eq!(validate_brightness(0)?, 0);
        assert_eq!(validate_brightness(100)?, 100);
        assert!(validate_brightness(101).is_err());

        for ui in 0..=4u8 {
            let raw = ui_speed_to_raw(ui)?;
            assert_eq!(raw, 4 - ui);
            assert_eq!(raw_speed_to_ui(raw)?, ui);
        }
        assert!(ui_speed_to_raw(5).is_err());
        assert!(raw_speed_to_ui(5).is_err());

        assert_eq!(validate_direction(0)?, 0);
        assert_eq!(validate_direction(1)?, 1);
        assert!(validate_direction(2).is_err());
        assert_eq!(parse_direction("left")?, 1);
        assert_eq!(parse_direction("right")?, 0);

        assert_eq!(validate_mode_flag(0)?, 0);
        assert_eq!(validate_mode_flag(1)?, 1);
        assert!(validate_mode_flag(2).is_err());
        assert!(!mode_flag_to_is_rgb(0)?);
        assert!(mode_flag_to_is_rgb(1)?);
        assert_eq!(is_rgb_to_mode_flag(false), 0);
        assert_eq!(is_rgb_to_mode_flag(true), 1);

        assert_eq!(validate_shape_id(7)?, 7);
        assert!(validate_shape_id(8).is_err());

        assert_eq!(validate_palette(0)?, 0);
        assert_eq!(validate_palette(7)?, 7);
        assert!(matches!(validate_palette(8), Err(Error::Validation(_))));
        assert!(matches!(validate_palette(255), Err(Error::Validation(_))));
        Ok(())
    }

    #[test]
    fn parse_encode_and_coalesce_17_and_22_byte_light_states() -> Result<()> {
        let mac_22 = [
            0x11, 0x19, 0x03, 0x00, 0x00, 0x00, 0x40, 0x00, 0x35, 0x00, 0x28, 0x02, 0x00, 0x00,
            0x6f, 0x00, 0x33, 0x00, 0xff, 0x00, 0x00, 0x02,
        ];
        let parsed_22 = parse_light_state(&mac_22)?;
        assert_eq!(parsed_22.schema, LightSchema::Extended22);
        assert_eq!(parsed_22.main.ui_speed(), 1);
        assert_eq!(encode_light_state(&parsed_22)?, mac_22);

        let legacy_17 = mac_22.get(..17).unwrap_or(&[]);
        let parsed_17 = parse_light_state(legacy_17)?;
        assert_eq!(parsed_17.schema, LightSchema::Legacy17);
        assert_eq!(parsed_17.shape, None);
        assert_eq!(encode_light_state(&parsed_17)?, legacy_17);

        let mut modified = mac_22;
        if let Some(s) = modified.get_mut(9) {
            *s = 2; // side.effect = Static
        }
        if let Some(s) = modified.get_mut(10) {
            *s = 20; // side.brightness = 20
        }
        if let Some(s) = modified.get_mut(14..17) {
            s.copy_from_slice(&[0x00, 0x44, 0xFF]); // side.rgb
        }
        let segments = diff_light_state_segments(&mac_22, &modified)?;
        assert_eq!(
            segments,
            vec![
                LightWriteSegment {
                    offset: 9,
                    data: vec![2, 20],
                },
                LightWriteSegment {
                    offset: 14,
                    data: vec![0x00, 0x44, 0xFF],
                },
            ]
        );

        let merged = coalesce_light_segments(&[(1, &[10]), (0, &[1]), (2, &[20, 30])])?;
        assert_eq!(
            merged,
            vec![LightWriteSegment {
                offset: 0,
                data: vec![1, 10, 20, 30],
            }]
        );
        Ok(())
    }

    #[test]
    fn per_key_mapping_and_signal_color_batching_match_air75_v3_table() -> Result<()> {
        let map = create_light_mapping(6, 16, 14, 3);
        assert_eq!(map.len(), 107);
        assert_eq!(map.first().copied().flatten(), Some(0));
        assert_eq!(map.get(14).copied().flatten(), Some(14));
        assert_eq!(map.get(15).copied().flatten(), Some(83));
        assert_eq!(map.get(16).copied().flatten(), Some(83));
        assert_eq!(map.get(17).copied().flatten(), None);
        assert_eq!(map.get(18).copied().flatten(), Some(15));
        assert_eq!(map.get(85).copied().flatten(), Some(82));
        assert_eq!(map.get(86).copied().flatten(), None);
        assert_eq!(map.get(87).copied().flatten(), Some(84));
        assert_eq!(map.get(106).copied().flatten(), Some(103));

        assert_eq!(matrix_index_to_led(0)?, Some(0));
        assert_eq!(matrix_index_to_led(15)?, None);
        assert_eq!(matrix_index_to_led(60)?, Some(83));
        assert_eq!(matrix_index_to_led(96)?, Some(83));
        assert_eq!(matrix_index_to_led(97)?, None);
        assert_eq!(row_col_to_led(3, 12)?, Some(83));
        assert_eq!(row_col_to_led(5, 15)?, Some(82));
        assert_eq!(side_led_to_led(0)?, 84);
        assert_eq!(side_led_to_led(19)?, 103);

        assert_eq!(key_name_to_led("ESC")?, 0);
        assert_eq!(key_name_to_led("KNOB_PRESS")?, 83);
        assert_eq!(key_name_to_led("KNOB_CCW")?, 83);
        assert_eq!(key_name_to_led("side_0")?, 84);
        assert_eq!(key_name_to_led("SIDE_19")?, 103);
        assert!(matches!(
            key_name_to_led("KNOB_CW"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            key_name_to_led("NO_SUCH_KEY"),
            Err(Error::Validation(_))
        ));

        let entries: Vec<(u8, [u8; 3])> = (0..15u8).map(|idx| (idx, [idx, 10, 20])).collect();
        let batches = encode_signal_color_batches(&entries)?;
        assert_eq!(batches.len(), 2);
        assert_eq!(batches.first().map(Vec::len), Some(56));
        assert_eq!(batches.get(1).map(Vec::len), Some(4));

        assert!(encode_signal_color_batches(&[(104, [1, 2, 3])]).is_err());
        Ok(())
    }

    #[test]
    fn key_name_to_led_matches_all_98_keymap_positions_and_preserves_per_key_aliases() -> Result<()>
    {
        for pos in crate::protocol::keymap::all_positions() {
            assert_eq!(
                matrix_index_to_led(pos.index)?,
                pos.led_idx,
                "matrix_index_to_led({}) mismatch with POSITIONS[{}].led_idx",
                pos.index,
                pos.index
            );

            let mut candidates: Vec<&str> = Vec::with_capacity(2 + pos.aliases.len());
            candidates.push(pos.name);
            if !pos.is_unused {
                candidates.push(pos.qmk_name);
            }
            candidates.extend_from_slice(pos.aliases);

            for candidate in candidates {
                let res = key_name_to_led(candidate);
                match pos.led_idx {
                    Some(expected_led) => {
                        let actual = res?;
                        assert_eq!(
                            actual, expected_led,
                            "candidate '{candidate}' for pos '{}' resolved to LED {actual}, expected {expected_led}",
                            pos.name
                        );
                    }
                    None => {
                        assert!(
                            matches!(res, Err(Error::Validation(ref msg)) if msg.contains("no addressable physical LED")),
                            "candidate '{candidate}' for pos '{}' (led_idx=None) returned {res:?}",
                            pos.name
                        );
                    }
                }
            }
        }

        // Preserve per-key-only aliases not listed in keymap::POSITIONS.
        for (alias, expected_led) in [
            ("MUTE", 83u8),
            ("VOLD", 83),
            ("~", 15),
            ("PERIOD", 68),
            ("SPACEBAR", 76),
            ("PAGEUP", 29),
            ("PAGEDOWN", 44),
            ("PSCR", 13),
            ("SIDE_LED_0", 84),
            ("LED_83", 83),
        ] {
            assert_eq!(key_name_to_led(alias)?, expected_led);
        }
        for no_led in ["VOL_UP", "VOLU"] {
            assert!(matches!(
                key_name_to_led(no_led),
                Err(Error::Validation(ref msg)) if msg.contains("no addressable physical LED")
            ));
        }
        Ok(())
    }

    #[test]
    fn parse_light_state_rejects_truncated_replies() {
        assert!(matches!(
            parse_light_state(&[0u8; 16]),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            parse_light_state_for_schema(&[0u8; 16], LightSchema::Legacy17),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            parse_light_state_for_schema(&[0u8; 21], LightSchema::Extended22),
            Err(Error::Protocol(_))
        ));
    }
}
