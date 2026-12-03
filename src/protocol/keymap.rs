//! Keymap position and keycode protocol codecs (`0xB1`..`0xB4`).

use serde::Serialize;

use crate::error::{Error, Result};
use crate::protocol::OsMode;

/// Total keymap layers across Mac (`0..=3`) and Windows (`4..=7`).
pub const KEYMAP_LAYERS: usize = 8;
/// Number of layers per OS mode (`Base`, `Fn1`, `Fn2`, `Fn3`).
pub const LAYERS_PER_MODE: usize = 4;
/// Physical matrix row count (`Air75 V3` ANSI).
pub const MATRIX_ROWS: usize = 6;
/// Physical matrix column count (`Air75 V3` ANSI).
pub const MATRIX_COLS: usize = 16;
/// Total cells in the `6x16` key matrix (`0..=95`).
pub const MATRIX_CELLS: usize = MATRIX_ROWS * MATRIX_COLS;
/// Extra non-matrix rotary slots (`96 = KNOB_CCW`, `97 = KNOB_CW`).
pub const EXTRA_SLOTS: usize = 2;
/// Key slots per layer (`6 * 16 + 2 = 98`).
pub const SLOTS_PER_LAYER: usize = MATRIX_CELLS + EXTRA_SLOTS;
/// Byte length of one encoded keymap layer (`98 * 2 = 196` big-endian `u16`s).
pub const LAYER_BYTE_LEN: usize = SLOTS_PER_LAYER * 2;
/// Total byte length of all 8 keymap layers (`8 * 196 = 1568` bytes).
pub const TOTAL_KEYMAP_BYTES: usize = KEYMAP_LAYERS * LAYER_BYTE_LEN;

/// Matrix slot index for the physical knob press (`(3, 12)`).
pub const KNOB_PRESS_INDEX: usize = 60;
/// Extra slot index for counter-clockwise knob rotation.
pub const KNOB_CCW_INDEX: usize = 96;
/// Extra slot index for clockwise knob rotation.
pub const KNOB_CW_INDEX: usize = 97;

/// Maximum valid macro slot ID (`0..=31`, encoded as `0x7700..=0x771F`).
pub const MAX_MACRO_ID: u8 = 31;

/// Unused matrix cell indices (`12` entries) that always hold `0x0000`.
pub const UNUSED_MATRIX_INDICES: [usize; 12] = [15, 30, 46, 62, 65, 77, 83, 84, 85, 87, 88, 89];

const CANONICAL_LAYER_NAMES: [&str; KEYMAP_LAYERS] = [
    "mac.base",
    "mac.fn1",
    "mac.fn2",
    "mac.fn3",
    "windows.base",
    "windows.fn1",
    "windows.fn2",
    "windows.fn3",
];

/// Physical or logical keymap slot in the `Air75 V3` `6x16 + 2` layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KeyPosition {
    pub index: usize,
    pub row: Option<u8>,
    pub col: Option<u8>,
    pub ui_pos: Option<u8>,
    pub led_idx: Option<u8>,
    pub name: &'static str,
    pub qmk_name: &'static str,
    pub aliases: &'static [&'static str],
    pub is_unused: bool,
    pub is_knob: bool,
}

#[allow(clippy::too_many_arguments)]
const fn key_pos(
    index: usize,
    row: u8,
    col: u8,
    ui_pos: u8,
    led_idx: u8,
    name: &'static str,
    qmk_name: &'static str,
    aliases: &'static [&'static str],
) -> KeyPosition {
    KeyPosition {
        index,
        row: Some(row),
        col: Some(col),
        ui_pos: Some(ui_pos),
        led_idx: Some(led_idx),
        name,
        qmk_name,
        aliases,
        is_unused: false,
        is_knob: index == KNOB_PRESS_INDEX,
    }
}

const fn unused_pos(index: usize, row: u8, col: u8, name: &'static str) -> KeyPosition {
    KeyPosition {
        index,
        row: Some(row),
        col: Some(col),
        ui_pos: None,
        led_idx: None,
        name,
        qmk_name: "UNUSED",
        aliases: &[],
        is_unused: true,
        is_knob: false,
    }
}

/// Complete 98-entry `Air75 V3` ANSI position catalog (`0..=97`).
pub const POSITIONS: [KeyPosition; SLOTS_PER_LAYER] = [
    // Row 0 (`0..=15`)
    key_pos(0, 0, 0, 0, 0, "ESC", "KC_ESC", &["KC_ESCAPE", "ESCAPE"]),
    key_pos(1, 0, 1, 1, 1, "F1", "KC_F1", &[]),
    key_pos(2, 0, 2, 2, 2, "F2", "KC_F2", &[]),
    key_pos(3, 0, 3, 3, 3, "F3", "KC_F3", &[]),
    key_pos(4, 0, 4, 4, 4, "F4", "KC_F4", &[]),
    key_pos(5, 0, 5, 5, 5, "F5", "KC_F5", &[]),
    key_pos(6, 0, 6, 6, 6, "F6", "KC_F6", &[]),
    key_pos(7, 0, 7, 7, 7, "F7", "KC_F7", &[]),
    key_pos(8, 0, 8, 8, 8, "F8", "KC_F8", &[]),
    key_pos(9, 0, 9, 9, 9, "F9", "KC_F9", &[]),
    key_pos(10, 0, 10, 10, 10, "F10", "KC_F10", &[]),
    key_pos(11, 0, 11, 11, 11, "F11", "KC_F11", &[]),
    key_pos(12, 0, 12, 12, 12, "F12", "KC_F12", &[]),
    key_pos(
        13,
        0,
        13,
        13,
        13,
        "SCREENSHOT",
        "KC_FN_WIN_AREA_SCREENSHOT",
        &["PRTSC", "PRTSCN", "KEY_SCREENSHOT"],
    ),
    key_pos(14, 0, 14, 14, 14, "INS", "KC_INS", &["INSERT", "KC_INSERT"]),
    unused_pos(15, 0, 15, "UNUSED_0_15"),
    // Row 1 (`16..=31`)
    key_pos(
        16,
        1,
        0,
        18,
        15,
        "GRV",
        "KC_GRV",
        &["GRAVE", "KC_GRAVE", "TILDE", "BACKTICK", "`"],
    ),
    key_pos(17, 1, 1, 19, 16, "1", "KC_1", &["NUM1"]),
    key_pos(18, 1, 2, 20, 17, "2", "KC_2", &["NUM2"]),
    key_pos(19, 1, 3, 21, 18, "3", "KC_3", &["NUM3"]),
    key_pos(20, 1, 4, 22, 19, "4", "KC_4", &["NUM4"]),
    key_pos(21, 1, 5, 23, 20, "5", "KC_5", &["NUM5"]),
    key_pos(22, 1, 6, 24, 21, "6", "KC_6", &["NUM6"]),
    key_pos(23, 1, 7, 25, 22, "7", "KC_7", &["NUM7"]),
    key_pos(24, 1, 8, 26, 23, "8", "KC_8", &["NUM8"]),
    key_pos(25, 1, 9, 27, 24, "9", "KC_9", &["NUM9"]),
    key_pos(26, 1, 10, 28, 25, "0", "KC_0", &["NUM0"]),
    key_pos(
        27,
        1,
        11,
        29,
        26,
        "MINS",
        "KC_MINS",
        &["MINUS", "KC_MINUS", "-"],
    ),
    key_pos(
        28,
        1,
        12,
        30,
        27,
        "EQL",
        "KC_EQL",
        &["EQUAL", "KC_EQUAL", "="],
    ),
    key_pos(
        29,
        1,
        13,
        31,
        28,
        "BSPC",
        "KC_BSPC",
        &["BACKSPACE", "KC_BACKSPACE", "BS"],
    ),
    unused_pos(30, 1, 14, "UNUSED_1_14"),
    key_pos(
        31,
        1,
        15,
        32,
        29,
        "PGUP",
        "KC_PGUP",
        &["PAGE_UP", "KC_PAGE_UP"],
    ),
    // Row 2 (`32..=47`)
    key_pos(32, 2, 0, 33, 30, "TAB", "KC_TAB", &[]),
    key_pos(33, 2, 1, 34, 31, "Q", "KC_Q", &[]),
    key_pos(34, 2, 2, 35, 32, "W", "KC_W", &[]),
    key_pos(35, 2, 3, 36, 33, "E", "KC_E", &[]),
    key_pos(36, 2, 4, 37, 34, "R", "KC_R", &[]),
    key_pos(37, 2, 5, 38, 35, "T", "KC_T", &[]),
    key_pos(38, 2, 6, 39, 36, "Y", "KC_Y", &[]),
    key_pos(39, 2, 7, 40, 37, "U", "KC_U", &[]),
    key_pos(40, 2, 8, 41, 38, "I", "KC_I", &[]),
    key_pos(41, 2, 9, 42, 39, "O", "KC_O", &[]),
    key_pos(42, 2, 10, 43, 40, "P", "KC_P", &[]),
    key_pos(
        43,
        2,
        11,
        44,
        41,
        "LBRC",
        "KC_LBRC",
        &["LEFT_BRACKET", "KC_LEFT_BRACKET", "["],
    ),
    key_pos(
        44,
        2,
        12,
        45,
        42,
        "RBRC",
        "KC_RBRC",
        &["RIGHT_BRACKET", "KC_RIGHT_BRACKET", "]"],
    ),
    key_pos(
        45,
        2,
        13,
        46,
        43,
        "BSLS",
        "KC_BSLS",
        &["BACKSLASH", "KC_BACKSLASH", "\\"],
    ),
    unused_pos(46, 2, 14, "UNUSED_2_14"),
    key_pos(
        47,
        2,
        15,
        47,
        44,
        "PGDN",
        "KC_PGDN",
        &["PAGE_DOWN", "KC_PAGE_DOWN"],
    ),
    // Row 3 (`48..=63`)
    key_pos(
        48,
        3,
        0,
        48,
        45,
        "CAPS",
        "KC_CAPS",
        &["CAPS_LOCK", "KC_CAPS_LOCK", "CAPSLOCK"],
    ),
    key_pos(49, 3, 1, 49, 46, "A", "KC_A", &[]),
    key_pos(50, 3, 2, 50, 47, "S", "KC_S", &[]),
    key_pos(51, 3, 3, 51, 48, "D", "KC_D", &[]),
    key_pos(52, 3, 4, 52, 49, "F", "KC_F", &[]),
    key_pos(53, 3, 5, 53, 50, "G", "KC_G", &[]),
    key_pos(54, 3, 6, 54, 51, "H", "KC_H", &[]),
    key_pos(55, 3, 7, 55, 52, "J", "KC_J", &[]),
    key_pos(56, 3, 8, 56, 53, "K", "KC_K", &[]),
    key_pos(57, 3, 9, 57, 54, "L", "KC_L", &[]),
    key_pos(
        58,
        3,
        10,
        58,
        55,
        "SCLN",
        "KC_SCLN",
        &["SEMICOLON", "KC_SEMICOLON", ";"],
    ),
    key_pos(
        59,
        3,
        11,
        59,
        56,
        "QUOT",
        "KC_QUOT",
        &["QUOTE", "KC_QUOTE", "'"],
    ),
    key_pos(
        60,
        3,
        12,
        16,
        83,
        "KNOB_PRESS",
        "KC_MUTE",
        &["KNOB", "MUTE_KNOB", "KNOB_MUTE", "KNOB_BTN", "KNOB_BUTTON"],
    ),
    key_pos(
        61,
        3,
        13,
        60,
        57,
        "ENT",
        "KC_ENT",
        &["ENTER", "KC_ENTER", "RETURN"],
    ),
    unused_pos(62, 3, 14, "UNUSED_3_14"),
    key_pos(63, 3, 15, 61, 58, "HOME", "KC_HOME", &[]),
    // Row 4 (`64..=79`)
    key_pos(
        64,
        4,
        0,
        62,
        59,
        "LSFT",
        "KC_LSFT",
        &["LEFT_SHIFT", "KC_LEFT_SHIFT", "LSHIFT"],
    ),
    unused_pos(65, 4, 1, "UNUSED_4_1"),
    key_pos(66, 4, 2, 63, 60, "Z", "KC_Z", &[]),
    key_pos(67, 4, 3, 64, 61, "X", "KC_X", &[]),
    key_pos(68, 4, 4, 65, 62, "C", "KC_C", &[]),
    key_pos(69, 4, 5, 66, 63, "V", "KC_V", &[]),
    key_pos(70, 4, 6, 67, 64, "B", "KC_B", &[]),
    key_pos(71, 4, 7, 68, 65, "N", "KC_N", &[]),
    key_pos(72, 4, 8, 69, 66, "M", "KC_M", &[]),
    key_pos(
        73,
        4,
        9,
        70,
        67,
        "COMM",
        "KC_COMM",
        &["COMMA", "KC_COMMA", ","],
    ),
    key_pos(74, 4, 10, 71, 68, "DOT", "KC_DOT", &["."]),
    key_pos(
        75,
        4,
        11,
        72,
        69,
        "SLSH",
        "KC_SLSH",
        &["SLASH", "KC_SLASH", "/"],
    ),
    key_pos(
        76,
        4,
        12,
        73,
        70,
        "RSFT",
        "KC_RSFT",
        &["RIGHT_SHIFT", "KC_RIGHT_SHIFT", "RSHIFT"],
    ),
    unused_pos(77, 4, 13, "UNUSED_4_13"),
    key_pos(78, 4, 14, 74, 71, "UP", "KC_UP", &["UP_ARROW"]),
    key_pos(79, 4, 15, 75, 72, "END", "KC_END", &[]),
    // Row 5 (`80..=95`)
    key_pos(
        80,
        5,
        0,
        76,
        73,
        "LCTL",
        "KC_LCTL",
        &["LEFT_CTRL", "KC_LEFT_CTRL", "LCTRL"],
    ),
    key_pos(
        81,
        5,
        1,
        77,
        74,
        "LWIN",
        "KC_LWIN",
        &[
            "LGUI",
            "KC_LGUI",
            "LCMD",
            "KC_LCMD",
            "LEFT_GUI",
            "KC_LEFT_GUI",
        ],
    ),
    key_pos(
        82,
        5,
        2,
        78,
        75,
        "LOPT",
        "KC_LOPT",
        &["LALT", "KC_LALT", "LEFT_ALT", "KC_LEFT_ALT"],
    ),
    unused_pos(83, 5, 3, "UNUSED_5_3"),
    unused_pos(84, 5, 4, "UNUSED_5_4"),
    unused_pos(85, 5, 5, "UNUSED_5_5"),
    key_pos(86, 5, 6, 79, 76, "SPC", "KC_SPC", &["SPACE", "KC_SPACE"]),
    unused_pos(87, 5, 7, "UNUSED_5_7"),
    unused_pos(88, 5, 8, "UNUSED_5_8"),
    unused_pos(89, 5, 9, "UNUSED_5_9"),
    key_pos(
        90,
        5,
        10,
        80,
        77,
        "ALGR",
        "KC_ALGR",
        &["RALT", "KC_RALT", "ROPT", "KC_ROPT", "RIGHT_ALT"],
    ),
    key_pos(91, 5, 11, 81, 78, "FN", "KC_FN1", &["FN1", "KC_FN"]),
    key_pos(
        92,
        5,
        12,
        82,
        79,
        "RCTL",
        "KC_RCTL",
        &["RIGHT_CTRL", "KC_RIGHT_CTRL", "RCTRL"],
    ),
    key_pos(93, 5, 13, 83, 80, "LEFT", "KC_LEFT", &["LEFT_ARROW"]),
    key_pos(94, 5, 14, 84, 81, "DOWN", "KC_DOWN", &["DOWN_ARROW"]),
    key_pos(
        95,
        5,
        15,
        85,
        82,
        "RGHT",
        "KC_RGHT",
        &["RIGHT", "KC_RIGHT", "RIGHT_ARROW"],
    ),
    // Extra rotary knob slots (`96..=97`)
    KeyPosition {
        index: KNOB_CCW_INDEX,
        row: None,
        col: None,
        ui_pos: Some(15),
        led_idx: Some(83),
        name: "KNOB_CCW",
        qmk_name: "KC_VOL_DOWN",
        aliases: &[
            "KNOB_LEFT",
            "VOL_DOWN_KNOB",
            "REDUCE_VOLUME",
            "KNOB_COUNTER_CLOCKWISE",
        ],
        is_unused: false,
        is_knob: true,
    },
    KeyPosition {
        index: KNOB_CW_INDEX,
        row: None,
        col: None,
        ui_pos: Some(17),
        led_idx: None,
        name: "KNOB_CW",
        qmk_name: "KC_VOL_UP",
        aliases: &[
            "KNOB_RIGHT",
            "VOL_UP_KNOB",
            "AMPLIFY_VOLUME",
            "KNOB_CLOCKWISE",
        ],
        is_unused: false,
        is_knob: true,
    },
];

/// Return all 98 key positions in matrix order.
pub const fn all_positions() -> &'static [KeyPosition] {
    &POSITIONS
}

/// Look up a position by linear matrix index (`0..=97`).
pub fn position_by_index(index: usize) -> Option<&'static KeyPosition> {
    POSITIONS.get(index)
}

/// Look up a matrix position by `(row, col)` (`row in 0..6`, `col in 0..16`).
pub fn position_by_row_col(row: u8, col: u8) -> Option<&'static KeyPosition> {
    let r = usize::from(row);
    let c = usize::from(col);
    if r >= MATRIX_ROWS || c >= MATRIX_COLS {
        return None;
    }
    POSITIONS.get(r * MATRIX_COLS + c)
}

/// Look up a key position by human key name, QMK physical name, or alias (case-insensitive).
pub fn position_by_name(name: &str) -> Option<&'static KeyPosition> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    POSITIONS.iter().find(|pos| {
        pos.name.eq_ignore_ascii_case(&upper)
            || (!pos.is_unused && pos.qmk_name.eq_ignore_ascii_case(&upper))
            || pos
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&upper))
    })
}

/// Return the canonical layer name (`"mac.base"` .. `"windows.fn3"`) for `layer` (`0..=7`).
pub fn layer_name(layer: u8) -> Option<&'static str> {
    CANONICAL_LAYER_NAMES.get(usize::from(layer)).copied()
}

/// Return the [`OsMode`] that owns `layer` (`0..=3` Mac, `4..=7` Windows).
pub fn layer_os_mode(layer: u8) -> Result<OsMode> {
    match layer {
        0..=3 => Ok(OsMode::Mac),
        4..=7 => Ok(OsMode::Windows),
        _ => Err(Error::Validation(format!(
            "layer index {layer} out of range 0..=7"
        ))),
    }
}

/// Parse a layer identifier (`"0"`..`"7"`, `"mac.base"`, `"mac.fn1"`, `"windows.fn3"`, etc.).
pub fn parse_layer(input: &str) -> Result<u8> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation("layer name cannot be empty".to_owned()));
    }
    let norm = trimmed.to_ascii_lowercase().replace([':', '/', '-'], ".");
    if let Ok(num) = norm.parse::<u8>() {
        if usize::from(num) < KEYMAP_LAYERS {
            return Ok(num);
        }
        return Err(Error::Validation(format!(
            "layer index {num} out of range 0..=7"
        )));
    }
    match norm.as_str() {
        "mac.base" | "mac.0" | "mac.l0" | "l0" | "layer0" => Ok(0),
        "mac.fn1" | "mac.fn" | "mac.1" | "mac.l1" | "l1" | "layer1" => Ok(1),
        "mac.fn2" | "mac.2" | "mac.l2" | "l2" | "layer2" => Ok(2),
        "mac.fn3" | "mac.3" | "mac.l3" | "l3" | "layer3" => Ok(3),
        "windows.base" | "win.base" | "windows.0" | "win.0" | "windows.l0" | "win.l0" | "l4"
        | "layer4" => Ok(4),
        "windows.fn1" | "windows.fn" | "win.fn1" | "win.fn" | "windows.1" | "win.1"
        | "windows.l1" | "win.l1" | "l5" | "layer5" => Ok(5),
        "windows.fn2" | "win.fn2" | "windows.2" | "win.2" | "windows.l2" | "win.l2" | "l6"
        | "layer6" => Ok(6),
        "windows.fn3" | "win.fn3" | "windows.3" | "win.3" | "windows.l3" | "win.l3" | "l7"
        | "layer7" => Ok(7),
        _ => Err(Error::Validation(format!(
            "unknown layer '{trimmed}' (expected 0..=7 or mac.base..windows.fn3)"
        ))),
    }
}

/// Compute the byte address for `(layer, key_index)` (`layer * 196 + key_index * 2`).
pub fn keymap_slot_addr(layer: u8, key_index: usize) -> Result<u16> {
    if usize::from(layer) >= KEYMAP_LAYERS {
        return Err(Error::Validation(format!(
            "layer index {layer} out of range 0..=7"
        )));
    }
    if key_index >= SLOTS_PER_LAYER {
        return Err(Error::Validation(format!(
            "key index {key_index} out of range 0..=97"
        )));
    }
    let byte_offset = usize::from(layer) * LAYER_BYTE_LEN + key_index * 2;
    u16::try_from(byte_offset)
        .map_err(|_| Error::Validation(format!("keymap byte offset {byte_offset} exceeds u16")))
}

/// Decode big-endian keymap bytes (`196`-byte layer multiples, up to `1568` bytes) into `[u16; 98]` layers.
pub fn parse_keymap_bytes(bytes: &[u8]) -> Result<Vec<[u16; SLOTS_PER_LAYER]>> {
    if bytes.is_empty()
        || !bytes.len().is_multiple_of(LAYER_BYTE_LEN)
        || bytes.len() > TOTAL_KEYMAP_BYTES
    {
        return Err(Error::Protocol(format!(
            "invalid keymap byte length {} (expected 1..={KEYMAP_LAYERS} layers of {LAYER_BYTE_LEN} bytes)",
            bytes.len()
        )));
    }
    let mut layers = Vec::with_capacity(bytes.len() / LAYER_BYTE_LEN);
    for layer_bytes in bytes.chunks_exact(LAYER_BYTE_LEN) {
        let mut slots = [0u16; SLOTS_PER_LAYER];
        for (dst, pair) in slots.iter_mut().zip(layer_bytes.chunks_exact(2)) {
            if let [hi, lo] = *pair {
                *dst = u16::from_be_bytes([hi, lo]);
            }
        }
        layers.push(slots);
    }
    Ok(layers)
}

/// Encode keymap layers (`1..=8` layers of `[u16; 98]`) into big-endian S4 wire bytes.
pub fn encode_keymap_bytes(layers: &[[u16; SLOTS_PER_LAYER]]) -> Result<Vec<u8>> {
    if layers.is_empty() || layers.len() > KEYMAP_LAYERS {
        return Err(Error::Validation(format!(
            "invalid layer count {} (expected 1..={KEYMAP_LAYERS})",
            layers.len()
        )));
    }
    let mut out = Vec::with_capacity(layers.len() * LAYER_BYTE_LEN);
    for layer in layers {
        for &code in layer {
            out.extend_from_slice(&code.to_be_bytes());
        }
    }
    Ok(out)
}

/// Build the `(addr, payload)` pair for `0xB4` (`RestoreUseLayers`).
pub fn build_restore_layers_payload(start_layer: u8, count: u8) -> Result<(u16, Vec<u8>)> {
    if count == 0 {
        return Err(Error::Validation(
            "restore layer count must be at least 1".to_owned(),
        ));
    }
    let end = usize::from(start_layer) + usize::from(count);
    if end > KEYMAP_LAYERS {
        return Err(Error::Validation(format!(
            "restore range {start_layer}..{end} exceeds {KEYMAP_LAYERS} keymap layers"
        )));
    }
    Ok((u16::from(start_layer), vec![0x00; usize::from(count)]))
}

/// Category of an S4 wire keycode in the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeycodeCategory {
    Special,
    Basic,
    Modifier,
    ConsumerMedia,
    Mouse,
    LayerOp,
    Macro,
    Lighting,
    Quantum,
    NuPhyFn,
}

/// Entry in the static S4 keycode reference catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct KeycodeEntry {
    pub code: u16,
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub category: KeycodeCategory,
    pub description: &'static str,
}

const fn kc(
    code: u16,
    name: &'static str,
    aliases: &'static [&'static str],
    category: KeycodeCategory,
    description: &'static str,
) -> KeycodeEntry {
    KeycodeEntry {
        code,
        name,
        aliases,
        category,
        description,
    }
}

/// Static S4 keycode catalog covering HID basic/modifiers, consumer/media, mouse, RGB, and `NuPhy` keys.
pub const KEYCODE_CATALOG: &[KeycodeEntry] = &[
    // Special
    kc(
        0x0000,
        "KC_NO",
        &["XXXXXXX", "NO", "NONE"],
        KeycodeCategory::Special,
        "Disabled / no-op key",
    ),
    kc(
        0x0001,
        "KC_TRNS",
        &["KC_TRANSPARENT", "_______", "TRNS", "TRANSPARENT"],
        KeycodeCategory::Special,
        "Transparent pass-through to lower layer",
    ),
    // Basic HID (0x0004..=0x00A4)
    kc(0x0004, "KC_A", &["A"], KeycodeCategory::Basic, "Letter A"),
    kc(0x0005, "KC_B", &["B"], KeycodeCategory::Basic, "Letter B"),
    kc(0x0006, "KC_C", &["C"], KeycodeCategory::Basic, "Letter C"),
    kc(0x0007, "KC_D", &["D"], KeycodeCategory::Basic, "Letter D"),
    kc(0x0008, "KC_E", &["E"], KeycodeCategory::Basic, "Letter E"),
    kc(0x0009, "KC_F", &["F"], KeycodeCategory::Basic, "Letter F"),
    kc(0x000A, "KC_G", &["G"], KeycodeCategory::Basic, "Letter G"),
    kc(0x000B, "KC_H", &["H"], KeycodeCategory::Basic, "Letter H"),
    kc(0x000C, "KC_I", &["I"], KeycodeCategory::Basic, "Letter I"),
    kc(0x000D, "KC_J", &["J"], KeycodeCategory::Basic, "Letter J"),
    kc(0x000E, "KC_K", &["K"], KeycodeCategory::Basic, "Letter K"),
    kc(0x000F, "KC_L", &["L"], KeycodeCategory::Basic, "Letter L"),
    kc(0x0010, "KC_M", &["M"], KeycodeCategory::Basic, "Letter M"),
    kc(0x0011, "KC_N", &["N"], KeycodeCategory::Basic, "Letter N"),
    kc(0x0012, "KC_O", &["O"], KeycodeCategory::Basic, "Letter O"),
    kc(0x0013, "KC_P", &["P"], KeycodeCategory::Basic, "Letter P"),
    kc(0x0014, "KC_Q", &["Q"], KeycodeCategory::Basic, "Letter Q"),
    kc(0x0015, "KC_R", &["R"], KeycodeCategory::Basic, "Letter R"),
    kc(0x0016, "KC_S", &["S"], KeycodeCategory::Basic, "Letter S"),
    kc(0x0017, "KC_T", &["T"], KeycodeCategory::Basic, "Letter T"),
    kc(0x0018, "KC_U", &["U"], KeycodeCategory::Basic, "Letter U"),
    kc(0x0019, "KC_V", &["V"], KeycodeCategory::Basic, "Letter V"),
    kc(0x001A, "KC_W", &["W"], KeycodeCategory::Basic, "Letter W"),
    kc(0x001B, "KC_X", &["X"], KeycodeCategory::Basic, "Letter X"),
    kc(0x001C, "KC_Y", &["Y"], KeycodeCategory::Basic, "Letter Y"),
    kc(0x001D, "KC_Z", &["Z"], KeycodeCategory::Basic, "Letter Z"),
    kc(0x001E, "KC_1", &["1"], KeycodeCategory::Basic, "Digit 1"),
    kc(0x001F, "KC_2", &["2"], KeycodeCategory::Basic, "Digit 2"),
    kc(0x0020, "KC_3", &["3"], KeycodeCategory::Basic, "Digit 3"),
    kc(0x0021, "KC_4", &["4"], KeycodeCategory::Basic, "Digit 4"),
    kc(0x0022, "KC_5", &["5"], KeycodeCategory::Basic, "Digit 5"),
    kc(0x0023, "KC_6", &["6"], KeycodeCategory::Basic, "Digit 6"),
    kc(0x0024, "KC_7", &["7"], KeycodeCategory::Basic, "Digit 7"),
    kc(0x0025, "KC_8", &["8"], KeycodeCategory::Basic, "Digit 8"),
    kc(0x0026, "KC_9", &["9"], KeycodeCategory::Basic, "Digit 9"),
    kc(0x0027, "KC_0", &["0"], KeycodeCategory::Basic, "Digit 0"),
    kc(
        0x0028,
        "KC_ENT",
        &["KC_ENTER", "ENT", "ENTER", "RETURN"],
        KeycodeCategory::Basic,
        "Enter / Return",
    ),
    kc(
        0x0029,
        "KC_ESC",
        &["KC_ESCAPE", "ESC", "ESCAPE"],
        KeycodeCategory::Basic,
        "Escape",
    ),
    kc(
        0x002A,
        "KC_BSPC",
        &["KC_BACKSPACE", "BSPC", "BACKSPACE"],
        KeycodeCategory::Basic,
        "Backspace",
    ),
    kc(0x002B, "KC_TAB", &["TAB"], KeycodeCategory::Basic, "Tab"),
    kc(
        0x002C,
        "KC_SPC",
        &["KC_SPACE", "SPC", "SPACE"],
        KeycodeCategory::Basic,
        "Spacebar",
    ),
    kc(
        0x002D,
        "KC_MINS",
        &["KC_MINUS", "MINS", "MINUS", "-"],
        KeycodeCategory::Basic,
        "Minus (-)",
    ),
    kc(
        0x002E,
        "KC_EQL",
        &["KC_EQUAL", "EQL", "EQUAL", "="],
        KeycodeCategory::Basic,
        "Equal (=)",
    ),
    kc(
        0x002F,
        "KC_LBRC",
        &["KC_LEFT_BRACKET", "LBRC", "LEFT_BRACKET", "["],
        KeycodeCategory::Basic,
        "Left Bracket ([)",
    ),
    kc(
        0x0030,
        "KC_RBRC",
        &["KC_RIGHT_BRACKET", "RBRC", "RIGHT_BRACKET", "]"],
        KeycodeCategory::Basic,
        "Right Bracket (])",
    ),
    kc(
        0x0031,
        "KC_BSLS",
        &["KC_BACKSLASH", "BSLS", "BACKSLASH", "\\"],
        KeycodeCategory::Basic,
        "Backslash (\\)",
    ),
    kc(
        0x0032,
        "KC_NUHS",
        &["KC_NONUS_HASH", "NUHS"],
        KeycodeCategory::Basic,
        "ISO Non-US # and ~",
    ),
    kc(
        0x0033,
        "KC_SCLN",
        &["KC_SEMICOLON", "SCLN", "SEMICOLON", ";"],
        KeycodeCategory::Basic,
        "Semicolon (;)",
    ),
    kc(
        0x0034,
        "KC_QUOT",
        &["KC_QUOTE", "QUOT", "QUOTE", "'"],
        KeycodeCategory::Basic,
        "Quote (')",
    ),
    kc(
        0x0035,
        "KC_GRV",
        &["KC_GRAVE", "GRV", "GRAVE", "TILDE", "`"],
        KeycodeCategory::Basic,
        "Grave / Backtick (`)",
    ),
    kc(
        0x0036,
        "KC_COMM",
        &["KC_COMMA", "COMM", "COMMA", ","],
        KeycodeCategory::Basic,
        "Comma (,)",
    ),
    kc(
        0x0037,
        "KC_DOT",
        &["DOT", "."],
        KeycodeCategory::Basic,
        "Period (.)",
    ),
    kc(
        0x0038,
        "KC_SLSH",
        &["KC_SLASH", "SLSH", "SLASH", "/"],
        KeycodeCategory::Basic,
        "Slash (/)",
    ),
    kc(
        0x0039,
        "KC_CAPS",
        &["KC_CAPS_LOCK", "CAPS", "CAPS_LOCK", "CAPSLOCK"],
        KeycodeCategory::Basic,
        "Caps Lock",
    ),
    kc(0x003A, "KC_F1", &["F1"], KeycodeCategory::Basic, "F1"),
    kc(0x003B, "KC_F2", &["F2"], KeycodeCategory::Basic, "F2"),
    kc(0x003C, "KC_F3", &["F3"], KeycodeCategory::Basic, "F3"),
    kc(0x003D, "KC_F4", &["F4"], KeycodeCategory::Basic, "F4"),
    kc(0x003E, "KC_F5", &["F5"], KeycodeCategory::Basic, "F5"),
    kc(0x003F, "KC_F6", &["F6"], KeycodeCategory::Basic, "F6"),
    kc(0x0040, "KC_F7", &["F7"], KeycodeCategory::Basic, "F7"),
    kc(0x0041, "KC_F8", &["F8"], KeycodeCategory::Basic, "F8"),
    kc(0x0042, "KC_F9", &["F9"], KeycodeCategory::Basic, "F9"),
    kc(0x0043, "KC_F10", &["F10"], KeycodeCategory::Basic, "F10"),
    kc(0x0044, "KC_F11", &["F11"], KeycodeCategory::Basic, "F11"),
    kc(0x0045, "KC_F12", &["F12"], KeycodeCategory::Basic, "F12"),
    kc(
        0x0046,
        "KC_PSCR",
        &["KC_PRINT_SCREEN", "PSCR", "PRINT_SCREEN", "PRTSC"],
        KeycodeCategory::Basic,
        "Print Screen",
    ),
    kc(
        0x0047,
        "KC_SCRL",
        &["KC_SCROLL_LOCK", "KC_BRMD", "SCRL", "SCROLL_LOCK"],
        KeycodeCategory::Basic,
        "Scroll Lock",
    ),
    kc(
        0x0048,
        "KC_PAUS",
        &["KC_PAUSE", "KC_BRK", "KC_BRMU", "PAUS", "PAUSE"],
        KeycodeCategory::Basic,
        "Pause / Break",
    ),
    kc(
        0x0049,
        "KC_INS",
        &["KC_INSERT", "INS", "INSERT"],
        KeycodeCategory::Basic,
        "Insert",
    ),
    kc(0x004A, "KC_HOME", &["HOME"], KeycodeCategory::Basic, "Home"),
    kc(
        0x004B,
        "KC_PGUP",
        &["KC_PAGE_UP", "PGUP", "PAGE_UP"],
        KeycodeCategory::Basic,
        "Page Up",
    ),
    kc(
        0x004C,
        "KC_DEL",
        &["KC_DELETE", "DEL", "DELETE"],
        KeycodeCategory::Basic,
        "Delete",
    ),
    kc(0x004D, "KC_END", &["END"], KeycodeCategory::Basic, "End"),
    kc(
        0x004E,
        "KC_PGDN",
        &["KC_PAGE_DOWN", "PGDN", "PAGE_DOWN"],
        KeycodeCategory::Basic,
        "Page Down",
    ),
    kc(
        0x004F,
        "KC_RGHT",
        &["KC_RIGHT", "RGHT", "RIGHT"],
        KeycodeCategory::Basic,
        "Right Arrow",
    ),
    kc(
        0x0050,
        "KC_LEFT",
        &["LEFT"],
        KeycodeCategory::Basic,
        "Left Arrow",
    ),
    kc(
        0x0051,
        "KC_DOWN",
        &["DOWN"],
        KeycodeCategory::Basic,
        "Down Arrow",
    ),
    kc(0x0052, "KC_UP", &["UP"], KeycodeCategory::Basic, "Up Arrow"),
    kc(
        0x0053,
        "KC_NUM",
        &["KC_NUM_LOCK", "NUM", "NUM_LOCK"],
        KeycodeCategory::Basic,
        "Keypad Num Lock",
    ),
    kc(
        0x0054,
        "KC_PSLS",
        &["KC_KP_SLASH", "PSLS"],
        KeycodeCategory::Basic,
        "Keypad /",
    ),
    kc(
        0x0055,
        "KC_PAST",
        &["KC_KP_ASTERISK", "PAST"],
        KeycodeCategory::Basic,
        "Keypad *",
    ),
    kc(
        0x0056,
        "KC_PMNS",
        &["KC_KP_MINUS", "PMNS"],
        KeycodeCategory::Basic,
        "Keypad -",
    ),
    kc(
        0x0057,
        "KC_PPLS",
        &["KC_KP_PLUS", "PPLS"],
        KeycodeCategory::Basic,
        "Keypad +",
    ),
    kc(
        0x0058,
        "KC_PENT",
        &["KC_KP_ENTER", "PENT"],
        KeycodeCategory::Basic,
        "Keypad Enter",
    ),
    kc(
        0x0059,
        "KC_P1",
        &["KC_KP_1", "P1"],
        KeycodeCategory::Basic,
        "Keypad 1",
    ),
    kc(
        0x005A,
        "KC_P2",
        &["KC_KP_2", "P2"],
        KeycodeCategory::Basic,
        "Keypad 2",
    ),
    kc(
        0x005B,
        "KC_P3",
        &["KC_KP_3", "P3"],
        KeycodeCategory::Basic,
        "Keypad 3",
    ),
    kc(
        0x005C,
        "KC_P4",
        &["KC_KP_4", "P4"],
        KeycodeCategory::Basic,
        "Keypad 4",
    ),
    kc(
        0x005D,
        "KC_P5",
        &["KC_KP_5", "P5"],
        KeycodeCategory::Basic,
        "Keypad 5",
    ),
    kc(
        0x005E,
        "KC_P6",
        &["KC_KP_6", "P6"],
        KeycodeCategory::Basic,
        "Keypad 6",
    ),
    kc(
        0x005F,
        "KC_P7",
        &["KC_KP_7", "P7"],
        KeycodeCategory::Basic,
        "Keypad 7",
    ),
    kc(
        0x0060,
        "KC_P8",
        &["KC_KP_8", "P8"],
        KeycodeCategory::Basic,
        "Keypad 8",
    ),
    kc(
        0x0061,
        "KC_P9",
        &["KC_KP_9", "P9"],
        KeycodeCategory::Basic,
        "Keypad 9",
    ),
    kc(
        0x0062,
        "KC_P0",
        &["KC_KP_0", "P0"],
        KeycodeCategory::Basic,
        "Keypad 0",
    ),
    kc(
        0x0063,
        "KC_PDOT",
        &["KC_KP_DOT", "PDOT"],
        KeycodeCategory::Basic,
        "Keypad .",
    ),
    kc(
        0x0064,
        "KC_NUBS",
        &["KC_NONUS_BACKSLASH", "NUBS"],
        KeycodeCategory::Basic,
        "ISO Non-US \\ and |",
    ),
    kc(
        0x0065,
        "KC_APP",
        &["KC_APPLICATION", "APP", "MENU_APP"],
        KeycodeCategory::Basic,
        "Application / Context Menu",
    ),
    kc(
        0x0066,
        "KC_KB_POWER",
        &[],
        KeycodeCategory::Basic,
        "System Power",
    ),
    kc(
        0x0067,
        "KC_PEQL",
        &["KC_KP_EQUAL", "PEQL"],
        KeycodeCategory::Basic,
        "Keypad =",
    ),
    kc(0x0068, "KC_F13", &["F13"], KeycodeCategory::Basic, "F13"),
    kc(
        0x0069,
        "KC_F14",
        &["F14"],
        KeycodeCategory::Basic,
        "F14 / Apple display brightness -",
    ),
    kc(
        0x006A,
        "KC_F15",
        &["F15"],
        KeycodeCategory::Basic,
        "F15 / Apple display brightness +",
    ),
    kc(0x006B, "KC_F16", &["F16"], KeycodeCategory::Basic, "F16"),
    kc(0x006C, "KC_F17", &["F17"], KeycodeCategory::Basic, "F17"),
    kc(0x006D, "KC_F18", &["F18"], KeycodeCategory::Basic, "F18"),
    kc(0x006E, "KC_F19", &["F19"], KeycodeCategory::Basic, "F19"),
    kc(0x006F, "KC_F20", &["F20"], KeycodeCategory::Basic, "F20"),
    kc(0x0070, "KC_F21", &["F21"], KeycodeCategory::Basic, "F21"),
    kc(0x0071, "KC_F22", &["F22"], KeycodeCategory::Basic, "F22"),
    kc(0x0072, "KC_F23", &["F23"], KeycodeCategory::Basic, "F23"),
    kc(0x0073, "KC_F24", &["F24"], KeycodeCategory::Basic, "F24"),
    kc(
        0x0074,
        "KC_EXECUTE",
        &["KC_EXEC"],
        KeycodeCategory::Basic,
        "Execute",
    ),
    kc(0x0075, "KC_HELP", &[], KeycodeCategory::Basic, "Help"),
    kc(0x0076, "KC_MENU", &[], KeycodeCategory::Basic, "Menu"),
    kc(
        0x0077,
        "KC_SELECT",
        &["KC_SLCT"],
        KeycodeCategory::Basic,
        "Select",
    ),
    kc(0x0078, "KC_STOP", &[], KeycodeCategory::Basic, "Stop"),
    kc(
        0x0079,
        "KC_AGAIN",
        &["KC_AGIN"],
        KeycodeCategory::Basic,
        "Again",
    ),
    kc(0x007A, "KC_UNDO", &[], KeycodeCategory::Basic, "Undo"),
    kc(0x007B, "KC_CUT", &[], KeycodeCategory::Basic, "Cut"),
    kc(0x007C, "KC_COPY", &[], KeycodeCategory::Basic, "Copy"),
    kc(
        0x007D,
        "KC_PASTE",
        &["KC_PSTE"],
        KeycodeCategory::Basic,
        "Paste",
    ),
    kc(0x007E, "KC_FIND", &[], KeycodeCategory::Basic, "Find"),
    kc(
        0x007F,
        "KC_KB_MUTE",
        &[],
        KeycodeCategory::Basic,
        "HID Keyboard Mute",
    ),
    kc(
        0x0080,
        "KC_KB_VOLUME_UP",
        &[],
        KeycodeCategory::Basic,
        "HID Keyboard Volume Up",
    ),
    kc(
        0x0081,
        "KC_KB_VOLUME_DOWN",
        &[],
        KeycodeCategory::Basic,
        "HID Keyboard Volume Down",
    ),
    kc(
        0x0082,
        "KC_LCAP",
        &["KC_LOCKING_CAPS_LOCK"],
        KeycodeCategory::Basic,
        "Locking Caps Lock",
    ),
    kc(
        0x0083,
        "KC_LNUM",
        &["KC_LOCKING_NUM_LOCK"],
        KeycodeCategory::Basic,
        "Locking Num Lock",
    ),
    kc(
        0x0084,
        "KC_LSCR",
        &["KC_LOCKING_SCROLL_LOCK"],
        KeycodeCategory::Basic,
        "Locking Scroll Lock",
    ),
    kc(
        0x0085,
        "KC_PCMM",
        &["KC_KP_COMMA"],
        KeycodeCategory::Basic,
        "Keypad Comma",
    ),
    kc(
        0x0086,
        "KC_KP_EQUAL_AS400",
        &[],
        KeycodeCategory::Basic,
        "Keypad = (AS/400)",
    ),
    kc(
        0x0087,
        "KC_RO",
        &["KC_INTERNATIONAL_1"],
        KeycodeCategory::Basic,
        "JIS \\ and _ (International 1)",
    ),
    kc(
        0x0088,
        "KC_KANA",
        &["KC_INTERNATIONAL_2"],
        KeycodeCategory::Basic,
        "JIS Katakana/Hiragana (International 2)",
    ),
    kc(
        0x0089,
        "KC_JYEN",
        &["KC_INTERNATIONAL_3"],
        KeycodeCategory::Basic,
        "JIS Yen and | (International 3)",
    ),
    kc(
        0x008A,
        "KC_HENK",
        &["KC_INTERNATIONAL_4"],
        KeycodeCategory::Basic,
        "JIS Henkan (International 4)",
    ),
    kc(
        0x008B,
        "KC_MHEN",
        &["KC_INTERNATIONAL_5"],
        KeycodeCategory::Basic,
        "JIS Muhenkan (International 5)",
    ),
    kc(
        0x008C,
        "KC_INTERNATIONAL_6",
        &[],
        KeycodeCategory::Basic,
        "International 6",
    ),
    kc(
        0x008D,
        "KC_INTERNATIONAL_7",
        &[],
        KeycodeCategory::Basic,
        "International 7",
    ),
    kc(
        0x008E,
        "KC_INTERNATIONAL_8",
        &[],
        KeycodeCategory::Basic,
        "International 8",
    ),
    kc(
        0x008F,
        "KC_INTERNATIONAL_9",
        &[],
        KeycodeCategory::Basic,
        "International 9",
    ),
    kc(
        0x0090,
        "KC_HAEN",
        &["KC_LANGUAGE_1"],
        KeycodeCategory::Basic,
        "Hangul/English toggle (Language 1)",
    ),
    kc(
        0x0091,
        "KC_HANJ",
        &["KC_LANGUAGE_2"],
        KeycodeCategory::Basic,
        "Hanja conversion (Language 2)",
    ),
    kc(
        0x0092,
        "KC_LANGUAGE_3",
        &[],
        KeycodeCategory::Basic,
        "Language 3",
    ),
    kc(
        0x0093,
        "KC_LANGUAGE_4",
        &[],
        KeycodeCategory::Basic,
        "Language 4",
    ),
    kc(
        0x0094,
        "KC_LANGUAGE_5",
        &[],
        KeycodeCategory::Basic,
        "Language 5",
    ),
    kc(
        0x0095,
        "KC_LANGUAGE_6",
        &[],
        KeycodeCategory::Basic,
        "Language 6",
    ),
    kc(
        0x0096,
        "KC_LANGUAGE_7",
        &[],
        KeycodeCategory::Basic,
        "Language 7",
    ),
    kc(
        0x0097,
        "KC_LANGUAGE_8",
        &[],
        KeycodeCategory::Basic,
        "Language 8",
    ),
    kc(
        0x0098,
        "KC_LANGUAGE_9",
        &[],
        KeycodeCategory::Basic,
        "Language 9",
    ),
    kc(
        0x0099,
        "KC_ERAS",
        &["KC_ALTERNATE_ERASE"],
        KeycodeCategory::Basic,
        "Alternate Erase",
    ),
    kc(
        0x009A,
        "KC_SYRQ",
        &["KC_SYSTEM_REQUEST"],
        KeycodeCategory::Basic,
        "SysReq / Attention",
    ),
    kc(
        0x009B,
        "KC_CNCL",
        &["KC_CANCEL"],
        KeycodeCategory::Basic,
        "Cancel",
    ),
    kc(
        0x009C,
        "KC_CLR",
        &["KC_CLEAR"],
        KeycodeCategory::Basic,
        "Clear",
    ),
    kc(
        0x009D,
        "KC_PRIR",
        &["KC_PRIOR"],
        KeycodeCategory::Basic,
        "Prior",
    ),
    kc(
        0x009E,
        "KC_RETN",
        &["KC_RETURN"],
        KeycodeCategory::Basic,
        "Return",
    ),
    kc(
        0x009F,
        "KC_SEPR",
        &["KC_SEPARATOR"],
        KeycodeCategory::Basic,
        "Separator",
    ),
    kc(0x00A0, "KC_OUT", &[], KeycodeCategory::Basic, "Out"),
    kc(0x00A1, "KC_OPER", &[], KeycodeCategory::Basic, "Oper"),
    kc(
        0x00A2,
        "KC_CLAG",
        &["KC_CLEAR_AGAIN"],
        KeycodeCategory::Basic,
        "Clear / Again",
    ),
    kc(
        0x00A3,
        "KC_CRSL",
        &["KC_CRSEL"],
        KeycodeCategory::Basic,
        "CrSel / Props",
    ),
    kc(
        0x00A4,
        "KC_EXSL",
        &["KC_EXSEL"],
        KeycodeCategory::Basic,
        "ExSel",
    ),
    // Consumer / Media (NV.allMapArr)
    kc(
        0x00A8,
        "KC_MUTE",
        &["MUTE", "KC_AUDIO_MUTE"],
        KeycodeCategory::ConsumerMedia,
        "Mute Audio",
    ),
    kc(
        0x00A9,
        "KC_VOL_UP",
        &["VOL_UP", "KC_VOLU", "VOLU", "KC_AUDIO_VOL_UP"],
        KeycodeCategory::ConsumerMedia,
        "Volume Up",
    ),
    kc(
        0x00AA,
        "KC_VOL_DOWN",
        &["VOL_DOWN", "KC_VOLD", "VOLD", "KC_AUDIO_VOL_DOWN"],
        KeycodeCategory::ConsumerMedia,
        "Volume Down",
    ),
    kc(
        0x00AB,
        "KC_MEDIA_NEXT",
        &["MEDIA_NEXT", "KC_MNXT", "MNXT", "KC_MEDIA_NEXT_TRACK"],
        KeycodeCategory::ConsumerMedia,
        "Media Next Track",
    ),
    kc(
        0x00AC,
        "KC_MEDIA_PREV",
        &["MEDIA_PREV", "KC_MPRV", "MPRV", "KC_MEDIA_PREV_TRACK"],
        KeycodeCategory::ConsumerMedia,
        "Media Previous Track",
    ),
    kc(
        0x00AD,
        "KC_MSTP",
        &["MSTP", "KC_MEDIA_STOP"],
        KeycodeCategory::ConsumerMedia,
        "Media Stop",
    ),
    kc(
        0x00AE,
        "KC_PLAY",
        &["PLAY", "KC_MPLY", "MPLY", "KC_MEDIA_PLAY_PAUSE"],
        KeycodeCategory::ConsumerMedia,
        "Media Play / Pause",
    ),
    kc(
        0x00AF,
        "KC_MEDIA_PLAYER",
        &["KC_MSEL", "KC_MEDIA_SELECT"],
        KeycodeCategory::ConsumerMedia,
        "Open default media player",
    ),
    kc(
        0x00B0,
        "KC_EJCT",
        &["KC_MEDIA_EJECT", "EJCT"],
        KeycodeCategory::ConsumerMedia,
        "Eject disc",
    ),
    kc(
        0x00B1,
        "KC_MAIL",
        &["MAIL"],
        KeycodeCategory::ConsumerMedia,
        "Open mail application",
    ),
    kc(
        0x00B2,
        "KC_CALC",
        &["KC_CALCULATOR", "CALC"],
        KeycodeCategory::ConsumerMedia,
        "Open calculator",
    ),
    kc(
        0x00B3,
        "KC_MYCM",
        &["KC_MY_COMPUTER", "MYCM"],
        KeycodeCategory::ConsumerMedia,
        "Open My Computer / File Explorer",
    ),
    kc(
        0x00B4,
        "KC_WSCH",
        &["KC_WWW_SEARCH"],
        KeycodeCategory::ConsumerMedia,
        "Browser Search",
    ),
    kc(
        0x00B5,
        "KC_WHOM",
        &["KC_WWW_HOME"],
        KeycodeCategory::ConsumerMedia,
        "Browser Home",
    ),
    kc(
        0x00B6,
        "KC_WBAK",
        &["KC_WWW_BACK"],
        KeycodeCategory::ConsumerMedia,
        "Browser Back",
    ),
    kc(
        0x00B7,
        "KC_WFWD",
        &["KC_WWW_FORWARD"],
        KeycodeCategory::ConsumerMedia,
        "Browser Forward",
    ),
    kc(
        0x00B8,
        "KC_WSTP",
        &["KC_WWW_STOP"],
        KeycodeCategory::ConsumerMedia,
        "Browser Stop",
    ),
    kc(
        0x00B9,
        "KC_WREF",
        &["KC_WWW_REFRESH"],
        KeycodeCategory::ConsumerMedia,
        "Browser Refresh",
    ),
    kc(
        0x00BA,
        "KC_WFAV",
        &["KC_WWW_FAVORITES"],
        KeycodeCategory::ConsumerMedia,
        "Browser Favorites",
    ),
    kc(
        0x00BD,
        "KC_BRIU",
        &["KC_BRIGHTNESS_UP", "BRIU"],
        KeycodeCategory::ConsumerMedia,
        "Display Brightness Up",
    ),
    kc(
        0x00BE,
        "KC_BRID",
        &["KC_BRIGHTNESS_DOWN", "BRID"],
        KeycodeCategory::ConsumerMedia,
        "Display Brightness Down",
    ),
    // Mouse keys
    kc(
        0x00D1,
        "KC_MS_BTN1",
        &["KC_BTN1"],
        KeycodeCategory::Mouse,
        "Mouse Button 1 (Left)",
    ),
    kc(
        0x00D2,
        "KC_MS_BTN2",
        &["KC_BTN2"],
        KeycodeCategory::Mouse,
        "Mouse Button 2 (Right)",
    ),
    kc(
        0x00D3,
        "KC_MS_BTN3",
        &["KC_BTN3"],
        KeycodeCategory::Mouse,
        "Mouse Button 3 (Middle)",
    ),
    kc(
        0x00D4,
        "KC_MS_BTN4",
        &["KC_BTN4"],
        KeycodeCategory::Mouse,
        "Mouse Button 4",
    ),
    kc(
        0x00D5,
        "KC_MS_BTN5",
        &["KC_BTN5"],
        KeycodeCategory::Mouse,
        "Mouse Button 5",
    ),
    kc(
        0x00D9,
        "KC_WH_U",
        &["KC_MS_WH_UP"],
        KeycodeCategory::Mouse,
        "Mouse Wheel Up",
    ),
    kc(
        0x00DA,
        "KC_WH_D",
        &["KC_MS_WH_DOWN"],
        KeycodeCategory::Mouse,
        "Mouse Wheel Down",
    ),
    kc(
        0x00DB,
        "KC_WH_L",
        &["KC_MS_WH_LEFT"],
        KeycodeCategory::Mouse,
        "Mouse Wheel Left",
    ),
    kc(
        0x00DC,
        "KC_WH_R",
        &["KC_MS_WH_RIGHT"],
        KeycodeCategory::Mouse,
        "Mouse Wheel Right",
    ),
    // Standard HID Modifiers (0x00E0..=0x00E7)
    kc(
        0x00E0,
        "KC_LCTL",
        &["KC_LEFT_CTRL", "LCTL", "LEFT_CTRL", "LCTRL"],
        KeycodeCategory::Modifier,
        "Left Control",
    ),
    kc(
        0x00E1,
        "KC_LSFT",
        &["KC_LEFT_SHIFT", "LSFT", "LEFT_SHIFT", "LSHIFT"],
        KeycodeCategory::Modifier,
        "Left Shift",
    ),
    kc(
        0x00E2,
        "KC_LALT",
        &["KC_LEFT_ALT", "KC_LOPT", "LALT", "LOPT", "LEFT_ALT"],
        KeycodeCategory::Modifier,
        "Left Alt / Option",
    ),
    kc(
        0x00E3,
        "KC_LGUI",
        &[
            "KC_LEFT_GUI",
            "KC_LCMD",
            "KC_LWIN",
            "LGUI",
            "LCMD",
            "LWIN",
            "LEFT_GUI",
        ],
        KeycodeCategory::Modifier,
        "Left GUI / Command / Win",
    ),
    kc(
        0x00E4,
        "KC_RCTL",
        &["KC_RIGHT_CTRL", "RCTL", "RIGHT_CTRL", "RCTRL"],
        KeycodeCategory::Modifier,
        "Right Control",
    ),
    kc(
        0x00E5,
        "KC_RSFT",
        &["KC_RIGHT_SHIFT", "RSFT", "RIGHT_SHIFT", "RSHIFT"],
        KeycodeCategory::Modifier,
        "Right Shift",
    ),
    kc(
        0x00E6,
        "KC_RALT",
        &[
            "KC_RIGHT_ALT",
            "KC_ROPT",
            "KC_ALGR",
            "RALT",
            "ROPT",
            "ALGR",
            "RIGHT_ALT",
        ],
        KeycodeCategory::Modifier,
        "Right Alt / Option / AltGr",
    ),
    kc(
        0x00E7,
        "KC_RGUI",
        &[
            "KC_RIGHT_GUI",
            "KC_RCMD",
            "KC_RWIN",
            "RGUI",
            "RCMD",
            "RWIN",
            "RIGHT_GUI",
        ],
        KeycodeCategory::Modifier,
        "Right GUI / Command / Win",
    ),
    // Backlight / RGB Controls (0x7821..=0x782A)
    kc(
        0x7821,
        "KC_FN_LIGHT_TOGGLE",
        &["KC_FN_PRE_LIGHT"],
        KeycodeCategory::Lighting,
        "Rotate between RGB lighting modes (also maps KC_FN_PRE_LIGHT)",
    ),
    kc(
        0x7822,
        "KC_FN_NEXT_LIGHT",
        &[],
        KeycodeCategory::Lighting,
        "Select next RGB lighting mode",
    ),
    kc(
        0x7823,
        "KC_FN_COLOR_DOWN",
        &[],
        KeycodeCategory::Lighting,
        "Select next RGB color",
    ),
    kc(
        0x7824,
        "KC_FN_COLOR_UP",
        &[],
        KeycodeCategory::Lighting,
        "Select previous RGB color",
    ),
    kc(
        0x7827,
        "KC_FN_LIGHT_UP",
        &[],
        KeycodeCategory::Lighting,
        "Increase main RGB brightness",
    ),
    kc(
        0x7828,
        "KC_FN_LIGHT_DOWN",
        &[],
        KeycodeCategory::Lighting,
        "Decrease main RGB brightness",
    ),
    kc(
        0x7829,
        "KC_FN_SPEED_FAST",
        &[],
        KeycodeCategory::Lighting,
        "Increase lighting effect speed",
    ),
    kc(
        0x782A,
        "KC_FN_SPEED_SLOWLY",
        &[],
        KeycodeCategory::Lighting,
        "Decrease lighting effect speed",
    ),
    // Quantum (0x7C59)
    kc(
        0x7C59,
        "KC_FN_KEYBOARD_LOCK",
        &[],
        KeycodeCategory::Quantum,
        "Lock keyboard input",
    ),
    // NuPhy / Wireless / macOS / App Keys (0x7E00..=0x7E57)
    kc(
        0x7E00,
        "KC_FN_BOOT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Enter bootloader mode",
    ),
    kc(
        0x7E01,
        "KC_FN_CONNECT_MODE_USB",
        &[],
        KeycodeCategory::NuPhyFn,
        "Switch to wired USB connection",
    ),
    kc(
        0x7E02,
        "KC_FN_CONNECT_MODE_RF24G",
        &[],
        KeycodeCategory::NuPhyFn,
        "Connect or pair 2.4GHz wireless",
    ),
    kc(
        0x7E03,
        "KC_FN_CONNECT_MODE_BLE1",
        &[],
        KeycodeCategory::NuPhyFn,
        "Connect or pair Bluetooth channel 1",
    ),
    kc(
        0x7E04,
        "KC_FN_CONNECT_MODE_BLE2",
        &[],
        KeycodeCategory::NuPhyFn,
        "Connect or pair Bluetooth channel 2",
    ),
    kc(
        0x7E05,
        "KC_FN_CONNECT_MODE_BLE3",
        &[],
        KeycodeCategory::NuPhyFn,
        "Connect or pair Bluetooth channel 3",
    ),
    kc(
        0x7E06,
        "KC_MAC_MISSION_CONTROL",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS Mission Control",
    ),
    kc(
        0x7E07,
        "KC_FN_MAC_SEARCH",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS Spotlight Search",
    ),
    kc(
        0x7E08,
        "KC_MAC_SIRI",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS Dictation / Siri",
    ),
    kc(
        0x7E09,
        "KC_MAC_LAUNCHPAD",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS Launchpad",
    ),
    kc(
        0x7E0A,
        "KC_FN_MAC_GLOBAL_SCREENSHOT",
        &["KC_FN_WIN_GLOBAL_SCREENSHOT"],
        KeycodeCategory::NuPhyFn,
        "Global full-screen screenshot (Mac/Win)",
    ),
    kc(
        0x7E0B,
        "KC_FN_WIN_AREA_SCREENSHOT",
        &["KC_FN_MAC_AREA_SCREENSHOT"],
        KeycodeCategory::NuPhyFn,
        "Area / region screenshot (Win/Mac)",
    ),
    kc(
        0x7E0C,
        "FN_KC_MAC_GLOBOL",
        &[
            "KC_MAC_GLOBE",
            "MAC_GLOBE",
            "GLOBE",
            "KC_GLOBE",
            "FN_KC_MAC_GLOBAL",
        ],
        KeycodeCategory::NuPhyFn,
        "macOS Globe / Fn key",
    ),
    kc(
        0x7E0D,
        "KC_FN_SIDE_LIGHT_UP",
        &[],
        KeycodeCategory::Lighting,
        "Increase side light brightness",
    ),
    kc(
        0x7E0E,
        "KC_FN_SIDE_LIGHT_DOWN",
        &[],
        KeycodeCategory::Lighting,
        "Decrease side light brightness",
    ),
    kc(
        0x7E0F,
        "KC_FN_SIDE_MODE_LOOP",
        &[],
        KeycodeCategory::Lighting,
        "Cycle side light mode",
    ),
    kc(
        0x7E10,
        "KC_FN_SIDE_COLOR_LOOP",
        &[],
        KeycodeCategory::Lighting,
        "Cycle side light color",
    ),
    kc(
        0x7E11,
        "KC_FN_SIDE_FAST",
        &[],
        KeycodeCategory::Lighting,
        "Increase side light speed",
    ),
    kc(
        0x7E12,
        "KC_FN_SIDE_SLOWLY",
        &[],
        KeycodeCategory::Lighting,
        "Decrease side light speed",
    ),
    kc(
        0x7E13,
        "KC_FN_RESET",
        &[],
        KeycodeCategory::NuPhyFn,
        "Reset keyboard settings",
    ),
    kc(
        0x7E14,
        "KC_FN_SLEEP_SWITCH",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle auto-sleep mode",
    ),
    kc(
        0x7E15,
        "KC_FN_BATTERY_SHOW",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle persistent battery indicator",
    ),
    kc(
        0x7E16,
        "KC_SYS_MAC_DND",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS Do Not Disturb",
    ),
    kc(
        0x7E18,
        "KC_FN_LIGHT_OFF",
        &[],
        KeycodeCategory::Lighting,
        "Turn off / toggle RGB backlight",
    ),
    kc(
        0x7E19,
        "KC_FN_LIGHT_TEST",
        &[],
        KeycodeCategory::Lighting,
        "RGB LED test mode",
    ),
    kc(
        0x7E1B,
        "KC_FN_COLOR_LOOP",
        &[],
        KeycodeCategory::Lighting,
        "Cycle lighting effect color",
    ),
    kc(
        0x7E1C,
        "KC_FN_LIGHT_LOOP",
        &[],
        KeycodeCategory::Lighting,
        "Two-way RGB brightness cycle",
    ),
    kc(
        0x7E1D,
        "KC_FN_SPEED_LOOP",
        &[],
        KeycodeCategory::Lighting,
        "Two-way RGB speed cycle",
    ),
    kc(
        0x7E1E,
        "KC_FN_WIN_KEY_LOCK",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle Windows key lock",
    ),
    kc(
        0x7E1F,
        "KC_FN_LIGHT_LEFT",
        &[],
        KeycodeCategory::Lighting,
        "Set lighting direction left",
    ),
    kc(
        0x7E20,
        "KC_FN_LIGHT_RIGHT",
        &[],
        KeycodeCategory::Lighting,
        "Set lighting direction right",
    ),
    kc(
        0x7E21,
        "KC_FN_TREND",
        &[],
        KeycodeCategory::Lighting,
        "Cycle lighting direction",
    ),
    kc(
        0x7E27,
        "KC_FN_DEBUG_STATUS",
        &[],
        KeycodeCategory::NuPhyFn,
        "Firmware debug status",
    ),
    kc(
        0x7E28,
        "KC_FN_PS_SHOW_OR_HIDE_RULERS",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Show/Hide rulers",
    ),
    kc(
        0x7E29,
        "KC_FN_PS_NEW_DUPLICATE_LAYER",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Duplicate layer",
    ),
    kc(
        0x7E2A,
        "KC_FN_PS_MERGE_LAYERS",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Merge layers",
    ),
    kc(
        0x7E2B,
        "KC_FN_PS_FILL",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Fill",
    ),
    kc(
        0x7E2C,
        "KC_FN_PS_LEVELS_ADJUSTMENT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Levels adjustment",
    ),
    kc(
        0x7E2D,
        "KC_FN_PS_ZOOM_IN",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Zoom in",
    ),
    kc(
        0x7E2E,
        "KC_FN_PS_ZOOM_OUT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Photoshop: Zoom out",
    ),
    kc(
        0x7E2F,
        "KC_FN_AI_SAVE_FOR_WEB",
        &[],
        KeycodeCategory::NuPhyFn,
        "Illustrator: Save for Web",
    ),
    kc(
        0x7E30,
        "KC_FN_AI_UNDO",
        &[],
        KeycodeCategory::NuPhyFn,
        "Illustrator: Undo",
    ),
    kc(
        0x7E31,
        "KC_FN_AI_SHOW_OR_HIDE_GUIDES",
        &[],
        KeycodeCategory::NuPhyFn,
        "Illustrator: Toggle guides",
    ),
    kc(
        0x7E32,
        "KC_FN_AI_ZOOM_IN",
        &[],
        KeycodeCategory::NuPhyFn,
        "Illustrator: Zoom in",
    ),
    kc(
        0x7E33,
        "KC_FN_AI_ZOOM_OUT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Illustrator: Zoom out",
    ),
    kc(
        0x7E34,
        "KC_FN_FIGMA_SHOW_OR_HIDE_UI",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Toggle UI",
    ),
    kc(
        0x7E35,
        "KC_FN_FIGMA_PIXEL_GRID",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Toggle pixel grid",
    ),
    kc(
        0x7E36,
        "KC_FN_FIGMA_ALIGN_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Align left",
    ),
    kc(
        0x7E37,
        "KC_FN_FIGMA_FLATTEN_SELECTION",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Flatten selection",
    ),
    kc(
        0x7E38,
        "KC_FN_FIGMA_STRIKETHROUGH",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Strikethrough",
    ),
    kc(
        0x7E39,
        "KC_FN_FIGMA_ZOOM_IN",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Zoom in",
    ),
    kc(
        0x7E3A,
        "KC_FN_FIGMA_ZOOM_OUT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Figma: Zoom out",
    ),
    kc(
        0x7E3B,
        "KC_FN_TOG_CAP_IND",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle Caps Lock indicator",
    ),
    kc(
        0x7E3C,
        "KC_FN_TOG_SIDE_LED",
        &[],
        KeycodeCategory::Lighting,
        "Toggle side LEDs",
    ),
    kc(
        0x7E3D,
        "KC_F_REVERSE",
        &[],
        KeycodeCategory::NuPhyFn,
        "Swap F1..F12 and media key functions",
    ),
    kc(
        0x7E3F,
        "KC_FN_MAC_SRT",
        &[],
        KeycodeCategory::NuPhyFn,
        "macOS shortcut key",
    ),
    kc(
        0x7E40,
        "KC_FN_WIN_LOCK_SCREEN",
        &[],
        KeycodeCategory::NuPhyFn,
        "Lock screen (Windows)",
    ),
    kc(
        0x7E41,
        "KC_FN_MAC_LOCK_SCREEN",
        &[],
        KeycodeCategory::NuPhyFn,
        "Lock screen (macOS)",
    ),
    kc(
        0x7E42,
        "KC_FN_MAC_FINDER_SEARCH",
        &[],
        KeycodeCategory::NuPhyFn,
        "Finder search (macOS)",
    ),
    kc(
        0x7E43,
        "KC_FN_MAC_FORCE_QUIT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Force quit application (macOS)",
    ),
    kc(
        0x7E44,
        "KC_FN_MAC_KC_EMOJI",
        &[],
        KeycodeCategory::NuPhyFn,
        "Emoji picker (macOS)",
    ),
    kc(
        0x7E45,
        "KC_FN_WIN_BACK_2_DESKTOP",
        &[],
        KeycodeCategory::NuPhyFn,
        "Show desktop (Windows)",
    ),
    kc(
        0x7E46,
        "KC_FN_WIN_TASK_MANAGER",
        &[],
        KeycodeCategory::NuPhyFn,
        "Task Manager (Windows)",
    ),
    kc(
        0x7E47,
        "KC_FN_TOUCH_SWITCH",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle touch bar",
    ),
    kc(
        0x7E48,
        "KC_FN_WIN_SWITCH_DESKTOPS_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Previous desktop (Windows)",
    ),
    kc(
        0x7E49,
        "KC_FN_WIN_SWITCH_DESKTOPS_RIGHT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Next desktop (Windows)",
    ),
    kc(
        0x7E4A,
        "KC_FN_MAC_SWITCH_DESKTOPS_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Previous desktop (macOS)",
    ),
    kc(
        0x7E4B,
        "KC_FN_MAC_SWITCH_DESKTOPS_RIGHT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Next desktop (macOS)",
    ),
    kc(
        0x7E4C,
        "KC_FN_WIN_TOUCH_PGM_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Previous app (Windows touch bar)",
    ),
    kc(
        0x7E4D,
        "KC_FN_WIN_TOUCH_PGM_RIGHT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Next app (Windows touch bar)",
    ),
    kc(
        0x7E4E,
        "KC_FN_MAC_TOUCH_PGM_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Previous app (macOS touch bar)",
    ),
    kc(
        0x7E4F,
        "KC_FN_MAC_TOUCH_PGM_RIGHT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Next app (macOS touch bar)",
    ),
    kc(
        0x7E50,
        "KC_FN_WIN_CTRL_CENTER",
        &[],
        KeycodeCategory::NuPhyFn,
        "Task View (Windows)",
    ),
    kc(
        0x7E51,
        "KC_FN_WINDOW_WELT_LEFT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Snap window left (Windows)",
    ),
    kc(
        0x7E52,
        "KC_FN_WINDOW_WELT_RIGHT",
        &[],
        KeycodeCategory::NuPhyFn,
        "Snap window right (Windows)",
    ),
    kc(
        0x7E53,
        "KC_FN_MAC_SHOW_DESKTOP",
        &[],
        KeycodeCategory::NuPhyFn,
        "Show desktop (macOS)",
    ),
    kc(
        0x7E54,
        "KC_FN_MAC_LINGO_SWITCH",
        &[],
        KeycodeCategory::NuPhyFn,
        "Switch input source (macOS)",
    ),
    kc(
        0x7E55,
        "KC_FN_WIN_DICTATE",
        &[],
        KeycodeCategory::NuPhyFn,
        "Voice dictation (Windows)",
    ),
    kc(
        0x7E56,
        "KC_FN_FLEXO1",
        &[],
        KeycodeCategory::NuPhyFn,
        "Tap \\ / Hold Shift",
    ),
    kc(
        0x7E57,
        "KC_FN_WIN_REPORT_REVERSE",
        &[],
        KeycodeCategory::NuPhyFn,
        "Toggle 6KRO / NKRO (Windows)",
    ),
];

/// Return the static S4 keycode reference catalog.
pub const fn keycode_catalog() -> &'static [KeycodeEntry] {
    KEYCODE_CATALOG
}

/// Look up a static catalog entry by wire `u16` code.
pub fn lookup_keycode(code: u16) -> Option<&'static KeycodeEntry> {
    KEYCODE_CATALOG.iter().find(|entry| entry.code == code)
}

/// Parse a human keycode string (`ESC`, `KC_CAPS`, `MO(2)`, `MACRO(0)`, `LCTL(KC_C)`, `0x00A8`, etc.) to S4 `u16`.
pub fn parse_keycode(input: &str) -> Result<u16> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation("keycode cannot be empty".to_owned()));
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if hex.is_empty() || hex.len() > 4 {
            return Err(Error::Validation(format!(
                "invalid hex keycode '{trimmed}' (expected 1..=4 hex digits)"
            )));
        }
        return u16::from_str_radix(hex, 16)
            .map_err(|_| Error::Validation(format!("invalid hex keycode '{trimmed}'")));
    }

    let upper = trimmed.to_ascii_uppercase();
    if let Some(entry) = KEYCODE_CATALOG.iter().find(|entry| {
        entry.name.eq_ignore_ascii_case(&upper)
            || entry
                .aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(&upper))
    }) {
        return Ok(entry.code);
    }

    if let Some(code) = parse_fn_layer_alias(&upper)? {
        return Ok(code);
    }
    if let Some(code) = parse_parameterized_keycode(&upper)? {
        return Ok(code);
    }
    if let Some(code) = parse_mod_wrapper_keycode(&upper)? {
        return Ok(code);
    }

    Err(Error::Validation(format!("unknown keycode '{trimmed}'")))
}

fn parse_fn_layer_alias(upper: &str) -> Result<Option<u16>> {
    let rest = upper
        .strip_prefix("KC_FN")
        .or_else(|| upper.strip_prefix("FN"));
    let Some(num_str) = rest else {
        return Ok(None);
    };
    if num_str.is_empty() || !num_str.chars().all(|c| c.is_ascii_digit()) {
        return Ok(None);
    }
    let layer = num_str
        .parse::<u16>()
        .map_err(|_| Error::Validation(format!("invalid Fn layer '{upper}'")))?;
    if layer > 31 {
        return Err(Error::Validation(format!(
            "Fn layer {layer} out of range 0..=31"
        )));
    }
    Ok(Some(0x5220 | layer))
}

fn parse_parameterized_keycode(upper: &str) -> Result<Option<u16>> {
    let Some((func, arg)) = split_call(upper) else {
        return Ok(None);
    };
    let code = match func {
        "TO" => 0x5200 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "MO" => 0x5220 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "DF" => 0x5240 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "TG" => 0x5260 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "OSL" => 0x5280 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "TT" => 0x52C0 | parse_u16_bounded(arg, 0, 31, "layer")?,
        "OSM" => 0x52A0 | parse_osm_mod(arg)?,
        "MACRO" => 0x7700 | parse_u16_bounded(arg, 0, u16::from(MAX_MACRO_ID), "macro_id")?,
        _ => return Ok(None),
    };
    Ok(Some(code))
}

fn parse_mod_wrapper_keycode(upper: &str) -> Result<Option<u16>> {
    let Some((func, inner)) = split_call(upper) else {
        return Ok(None);
    };
    let Some(mod_mask) = mod_mask_from_name(func) else {
        return Ok(None);
    };
    let inner_code = parse_keycode(inner)?;
    let is_basic_hid = (0x0004..=0x00A4).contains(&inner_code);
    let is_mod_combo = (0x0100..=0x1FFF).contains(&inner_code);
    if !is_basic_hid && !is_mod_combo {
        return Err(Error::Validation(format!(
            "cannot wrap non-basic keycode '{inner}' (0x{inner_code:04x}) with modifier '{func}'"
        )));
    }
    let existing_mods = (inner_code >> 8) & 0x1F;
    let combined_mods = existing_mods | mod_mask;
    let basic = inner_code & 0x00FF;
    if basic == 0 {
        return Err(Error::Validation(format!(
            "modifier wrapper '{func}({inner})' requires a non-zero base keycode"
        )));
    }
    Ok(Some((combined_mods << 8) | basic))
}

fn split_call(upper: &str) -> Option<(&str, &str)> {
    let open = upper.find('(')?;
    let rest = upper.strip_suffix(')')?;
    if open >= rest.len() {
        return None;
    }
    let func = rest.get(..open)?.trim();
    let arg = rest.get(open + 1..)?.trim();
    if func.is_empty() || arg.is_empty() {
        return None;
    }
    Some((func, arg))
}

fn parse_u16_bounded(arg: &str, min: u16, max: u16, label: &str) -> Result<u16> {
    let value = arg
        .parse::<u16>()
        .map_err(|_| Error::Validation(format!("invalid {label} '{arg}'")))?;
    if value < min || value > max {
        return Err(Error::Validation(format!(
            "{label} {value} out of range {min}..={max}"
        )));
    }
    Ok(value)
}

fn parse_osm_mod(arg: &str) -> Result<u16> {
    if let Some(mask) = mod_mask_from_name(arg.strip_prefix("MOD_").unwrap_or(arg)) {
        return Ok(mask);
    }
    if let Some(hex) = arg.strip_prefix("0X") {
        let mask = u16::from_str_radix(hex, 16)
            .map_err(|_| Error::Validation(format!("invalid OSM mask '{arg}'")))?;
        if mask <= 0x1F {
            return Ok(mask);
        }
        return Err(Error::Validation(format!(
            "OSM mask 0x{mask:02x} out of range 0x00..=0x1f"
        )));
    }
    parse_u16_bounded(arg, 0, 0x1F, "OSM modifier mask")
}

fn mod_mask_from_name(name: &str) -> Option<u16> {
    match name {
        "LCTL" | "C" => Some(0x01),
        "LSFT" | "S" => Some(0x02),
        "LALT" | "LOPT" | "A" => Some(0x04),
        "LGUI" | "LCMD" | "LWIN" | "G" => Some(0x08),
        "RCTL" => Some(0x11),
        "RSFT" => Some(0x12),
        "RALT" | "ROPT" | "ALGR" => Some(0x14),
        "RGUI" | "RCMD" | "RWIN" => Some(0x18),
        "LCA" => Some(0x05),
        "LCG" => Some(0x09),
        "LSA" => Some(0x06),
        "LSG" | "SGUI" => Some(0x0A),
        "MEH" => Some(0x07),
        "HYPR" => Some(0x0F),
        _ => None,
    }
}

/// Format an S4 `u16` wire keycode as a human-readable QMK/`NuPhy` name or `0xXXXX` fallback.
pub fn format_keycode(code: u16) -> String {
    if let Some(entry) = lookup_keycode(code) {
        return entry.name.to_owned();
    }
    match code {
        0x0100..=0x1FFF => format_mod_keycode(code),
        0x5200..=0x521F => format!("TO({})", code & 0x1F),
        0x5220..=0x523F => format!("MO({})", code & 0x1F),
        0x5240..=0x525F => format!("DF({})", code & 0x1F),
        0x5260..=0x527F => format!("TG({})", code & 0x1F),
        0x5280..=0x529F => format!("OSL({})", code & 0x1F),
        0x52A0..=0x52BF => format!("OSM(0x{:02x})", code & 0x1F),
        0x52C0..=0x52DF => format!("TT({})", code & 0x1F),
        0x7700..=0x771F => format!("MACRO({})", code & 0x1F),
        _ => format!("0x{code:04x}"),
    }
}

fn format_mod_keycode(code: u16) -> String {
    let mods = (code >> 8) & 0x1F;
    let basic = code & 0x00FF;
    let Some(base_entry) = lookup_keycode(basic) else {
        return format!("0x{code:04x}");
    };
    let right = (mods & 0x10) != 0;
    let mut parts = Vec::new();
    if (mods & 0x01) != 0 {
        parts.push(if right { "RCTL" } else { "LCTL" });
    }
    if (mods & 0x02) != 0 {
        parts.push(if right { "RSFT" } else { "LSFT" });
    }
    if (mods & 0x04) != 0 {
        parts.push(if right { "RALT" } else { "LALT" });
    }
    if (mods & 0x08) != 0 {
        parts.push(if right { "RGUI" } else { "LGUI" });
    }
    if parts.is_empty() {
        return format!("0x{code:04x}");
    }
    let mut out = base_entry.name.to_owned();
    for wrapper in parts.iter().rev() {
        out = format!("{wrapper}({out})");
    }
    out
}

/// Extract the macro slot ID (`0..=31`) if `code` is a macro binding (`0x7700..=0x771F`).
pub fn macro_id_from_keycode(code: u16) -> Option<u8> {
    if (0x7700..=0x771F).contains(&code) {
        u8::try_from(code & 0x1F).ok()
    } else {
        None
    }
}

/// Build a macro binding wire keycode (`[0x77, macro_id]`) for `macro_id in 0..=31`.
pub fn macro_keycode(macro_id: u8) -> Result<u16> {
    if macro_id > MAX_MACRO_ID {
        return Err(Error::Validation(format!(
            "macro_id {macro_id} out of range 0..={MAX_MACRO_ID}"
        )));
    }
    Ok(0x7700 | u16::from(macro_id))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn position_catalog_has_exact_84_keys_12_gaps_and_2_knob_rotaries() {
        assert_eq!(POSITIONS.len(), 98);
        let unused_count = POSITIONS.iter().filter(|p| p.is_unused).count();
        let active_matrix_count = POSITIONS
            .iter()
            .filter(|p| !p.is_unused && p.row.is_some())
            .count();
        let extra_count = POSITIONS.iter().filter(|p| p.row.is_none()).count();
        assert_eq!(unused_count, 12);
        assert_eq!(active_matrix_count, 84);
        assert_eq!(extra_count, 2);

        let actual_unused: Vec<usize> = POSITIONS
            .iter()
            .filter(|p| p.is_unused)
            .map(|p| p.index)
            .collect();
        assert_eq!(actual_unused, UNUSED_MATRIX_INDICES);

        let mut seen = BTreeSet::new();
        for (idx, pos) in POSITIONS.iter().enumerate() {
            assert_eq!(pos.index, idx);
            assert!(
                seen.insert(pos.name.to_ascii_uppercase()),
                "duplicate name {}",
                pos.name
            );
            if !pos.is_unused {
                assert!(
                    seen.insert(pos.qmk_name.to_ascii_uppercase()),
                    "duplicate qmk_name {}",
                    pos.qmk_name
                );
            }
            for &alias in pos.aliases {
                assert!(
                    seen.insert(alias.to_ascii_uppercase()),
                    "duplicate alias {alias}"
                );
            }
        }
    }

    #[test]
    fn position_lookups_cover_aliases_knob_and_row_col() {
        assert_eq!(position_by_name("caps").map(|p| p.index), Some(48));
        assert_eq!(position_by_name("KC_CAPS").map(|p| p.index), Some(48));
        assert_eq!(position_by_name("KC_CAPS_LOCK").map(|p| p.index), Some(48));
        assert_eq!(position_by_name("f4").map(|p| p.index), Some(4));
        assert_eq!(position_by_name("esc").map(|p| p.index), Some(0));
        assert_eq!(position_by_name("knob").map(|p| p.index), Some(60));
        assert_eq!(position_by_name("KNOB_PRESS").map(|p| p.index), Some(60));
        assert_eq!(position_by_name("MUTE_KNOB").map(|p| p.index), Some(60));
        assert_eq!(position_by_name("knob_ccw").map(|p| p.index), Some(96));
        assert_eq!(position_by_name("KNOB_CW").map(|p| p.index), Some(97));
        assert_eq!(position_by_row_col(3, 12).map(|p| p.index), Some(60));
        assert_eq!(position_by_row_col(0, 15).map(|p| p.is_unused), Some(true));
        assert_eq!(position_by_row_col(6, 0), None);
        assert_eq!(position_by_index(97).map(|p| p.name), Some("KNOB_CW"));
        assert_eq!(position_by_index(98), None);
    }

    #[test]
    fn keycode_parse_format_roundtrip_and_collisions() -> Result<()> {
        assert_eq!(parse_keycode("ESC")?, 0x0029);
        assert_eq!(parse_keycode("kc_caps_lock")?, 0x0039);
        assert_eq!(parse_keycode("MO(2)")?, 0x5222);
        assert_eq!(parse_keycode("KC_FN2")?, 0x5222);
        assert_eq!(parse_keycode("MACRO(0)")?, 0x7700);
        assert_eq!(parse_keycode("MACRO(31)")?, 0x771F);
        assert!(parse_keycode("MACRO(32)").is_err());
        assert_eq!(parse_keycode("LCTL(LSFT(KC_T))")?, 0x0317);
        assert_eq!(format_keycode(0x0317), "LCTL(LSFT(KC_T))");
        assert_eq!(parse_keycode(&format_keycode(0x0317))?, 0x0317);
        assert_eq!(parse_keycode("0xabcd")?, 0xABCD);
        assert_eq!(format_keycode(0xABCD), "0xabcd");

        // NV.allMapArr collision checks
        assert_eq!(parse_keycode("KC_FN_LIGHT_TOGGLE")?, 0x7821);
        assert_eq!(parse_keycode("KC_FN_PRE_LIGHT")?, 0x7821);
        assert_eq!(format_keycode(0x7821), "KC_FN_LIGHT_TOGGLE");

        assert_eq!(parse_keycode("KC_FN_MAC_GLOBAL_SCREENSHOT")?, 0x7E0A);
        assert_eq!(parse_keycode("KC_FN_WIN_GLOBAL_SCREENSHOT")?, 0x7E0A);
        assert_eq!(parse_keycode("KC_FN_WIN_AREA_SCREENSHOT")?, 0x7E0B);
        assert_eq!(parse_keycode("KC_FN_MAC_AREA_SCREENSHOT")?, 0x7E0B);
        assert_eq!(parse_keycode("FN_KC_MAC_GLOBOL")?, 0x7E0C);
        assert_eq!(format_keycode(0x7E0C), "FN_KC_MAC_GLOBOL");

        // 0x7E3F..=0x7E57 +1 wire offset checks
        assert_eq!(parse_keycode("KC_FN_MAC_KC_EMOJI")?, 0x7E44);
        assert_eq!(format_keycode(0x7E44), "KC_FN_MAC_KC_EMOJI");
        assert_eq!(parse_keycode("KC_FN_MAC_SHOW_DESKTOP")?, 0x7E53);
        assert_eq!(parse_keycode("KC_FN_MAC_LINGO_SWITCH")?, 0x7E54);
        assert_eq!(parse_keycode("KC_FN_WIN_REPORT_REVERSE")?, 0x7E57);
        assert_eq!(macro_id_from_keycode(0x7705), Some(5));
        assert_eq!(macro_keycode(5)?, 0x7705);
        assert!(macro_keycode(32).is_err());

        // Reject wrapping non-basic keycodes or zero
        assert!(parse_keycode("LCTL(KC_MUTE)").is_err());
        assert!(parse_keycode("LCTL(MO(1))").is_err());
        assert!(parse_keycode("LCTL(KC_NO)").is_err());
        assert!(parse_keycode("0x12345").is_err());
        assert!(parse_keycode("").is_err());
        Ok(())
    }

    #[test]
    fn keycode_catalog_has_unique_codes_names_and_aliases() {
        let mut codes = BTreeSet::new();
        let mut names = BTreeSet::new();
        for entry in KEYCODE_CATALOG {
            assert!(
                codes.insert(entry.code),
                "duplicate catalog code 0x{:04x}",
                entry.code
            );
            assert!(
                names.insert(entry.name.to_ascii_uppercase()),
                "duplicate catalog name {}",
                entry.name
            );
            for &alias in entry.aliases {
                assert!(
                    names.insert(alias.to_ascii_uppercase()),
                    "duplicate catalog alias {alias}"
                );
            }
        }
    }

    #[test]
    fn mock_default_keymap_roundtrips_every_keycode_by_name() -> Result<()> {
        let mock = crate::hid::MockTransport::fw_2_0_0_7();
        let layers = parse_keymap_bytes(mock.keymaps_default())?;
        assert_eq!(layers.len(), 8);
        for layer in &layers {
            for &code in layer {
                let name = format_keycode(code);
                assert!(
                    !name.starts_with("0x"),
                    "default keycode 0x{code:04x} missing named catalog entry"
                );
                assert_eq!(parse_keycode(&name)?, code);
            }
        }
        let reencoded = encode_keymap_bytes(&layers)?;
        assert_eq!(reencoded, mock.keymaps_default());
        Ok(())
    }

    #[test]
    fn layer_parsing_and_restore_payload_builder() -> Result<()> {
        assert_eq!(parse_layer("0")?, 0);
        assert_eq!(parse_layer("mac.base")?, 0);
        assert_eq!(parse_layer("mac.fn")?, 1);
        assert_eq!(parse_layer("win.fn2")?, 6);
        assert_eq!(parse_layer("windows.fn3")?, 7);
        assert!(parse_layer("8").is_err());
        assert!(parse_layer("linux.base").is_err());

        assert_eq!(layer_name(0), Some("mac.base"));
        assert_eq!(layer_name(7), Some("windows.fn3"));
        assert_eq!(layer_os_mode(3)?, OsMode::Mac);
        assert_eq!(layer_os_mode(4)?, OsMode::Windows);

        assert_eq!(keymap_slot_addr(0, 48)?, 96);
        assert_eq!(keymap_slot_addr(6, 92)?, 6 * 196 + 92 * 2);

        assert_eq!(build_restore_layers_payload(0, 4)?, (0, vec![0; 4]));
        assert_eq!(build_restore_layers_payload(0, 8)?, (0, vec![0; 8]));
        assert!(build_restore_layers_payload(5, 4).is_err());
        assert!(build_restore_layers_payload(0, 0).is_err());
        Ok(())
    }
}
