//! Macro memory layout and action record protocol codecs (`0xC2`/`0xC3`).

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Maximum number of macro slots per OS profile (`macro_id` `0..=31`).
pub const MACRO_SLOTS: usize = 32;
/// Byte size of one OS mode macro region (`0xC2`/`0xC3`).
pub const MACRO_REGION_BYTES: usize = 2048;
/// Byte size of the `32 x u16_le` slot pointer header at the start of a macro region.
pub const MACRO_HEADER_BYTES: usize = 64;
/// Byte offset where the 4-byte action pool begins (`MACRO_HEADER_BYTES`).
pub const MACRO_POOL_START: usize = 64;
/// Maximum number of 4-byte macro actions across all slots in one OS mode (`(2048 - 64) / 4`).
pub const MACRO_MAX_ACTIONS: usize = 496;
/// Action `flags` bit indicating key press (`1 = PressDown`, `0 = LiftUp`).
pub const FLAG_PRESS_DOWN: u8 = 0x40;
/// Action `flags` bit indicating the final action of a macro (`isEnd`).
pub const FLAG_IS_END: u8 = 0x80;

const MACRO_ACTION_BYTES: usize = 4;
const KEYMAP_BYTES: usize = 1568;
const KEYMAP_SLOTS_PER_LAYER: usize = 98;
const KEYMAP_LAYER_BYTES: usize = KEYMAP_SLOTS_PER_LAYER * 2;
const KEYCODE_LEFT_SHIFT: u8 = 0xE1;
const MACRO_BIND_HIGH_BYTE: u8 = 0x77;

/// Single 4-byte S4 macro action record (`[delay_lo, delay_hi, flags, keycode_u8]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroAction {
    pub delay_ms: u16,
    pub key_down: bool,
    pub keycode: u8,
}

/// Decoded or encodable macro slot (`macro_id` in `0..=31`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroSlot {
    pub macro_id: u8,
    pub actions: Vec<MacroAction>,
}

/// High-level macro authoring step compiled into [`MacroAction`] records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacroStep {
    KeyDown { key: String, delay_ms: u16 },
    KeyUp { key: String, delay_ms: u16 },
    Tap { key: String, delay_ms: u16 },
    DelayMs(u16),
    Text { text: String, delay_ms: u16 },
}

/// Reference to a macro slot (`[0x77, macro_id]`) inside a keymap layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroKeyReference {
    pub layer: u8,
    pub layer_name: String,
    pub key_index: u8,
    pub key_name: String,
}

/// Primary QMK names and aliases for standard 8-bit HID keycodes (`0x04..=0xE7`).
const HID_KEYCODE_TABLE: &[(&str, u8)] = &[
    ("A", 0x04),
    ("B", 0x05),
    ("C", 0x06),
    ("D", 0x07),
    ("E", 0x08),
    ("F", 0x09),
    ("G", 0x0A),
    ("H", 0x0B),
    ("I", 0x0C),
    ("J", 0x0D),
    ("K", 0x0E),
    ("L", 0x0F),
    ("M", 0x10),
    ("N", 0x11),
    ("O", 0x12),
    ("P", 0x13),
    ("Q", 0x14),
    ("R", 0x15),
    ("S", 0x16),
    ("T", 0x17),
    ("U", 0x18),
    ("V", 0x19),
    ("W", 0x1A),
    ("X", 0x1B),
    ("Y", 0x1C),
    ("Z", 0x1D),
    ("1", 0x1E),
    ("2", 0x1F),
    ("3", 0x20),
    ("4", 0x21),
    ("5", 0x22),
    ("6", 0x23),
    ("7", 0x24),
    ("8", 0x25),
    ("9", 0x26),
    ("0", 0x27),
    ("ENTER", 0x28),
    ("ENT", 0x28),
    ("RETURN_KEY", 0x28),
    ("ESCAPE", 0x29),
    ("ESC", 0x29),
    ("BACKSPACE", 0x2A),
    ("BSPC", 0x2A),
    ("TAB", 0x2B),
    ("SPACE", 0x2C),
    ("SPC", 0x2C),
    ("MINUS", 0x2D),
    ("MINS", 0x2D),
    ("EQUAL", 0x2E),
    ("EQL", 0x2E),
    ("LEFT_BRACKET", 0x2F),
    ("LBRC", 0x2F),
    ("RIGHT_BRACKET", 0x30),
    ("RBRC", 0x30),
    ("BACKSLASH", 0x31),
    ("BSLS", 0x31),
    ("NONUS_HASH", 0x32),
    ("NUHS", 0x32),
    ("SEMICOLON", 0x33),
    ("SCLN", 0x33),
    ("QUOTE", 0x34),
    ("QUOT", 0x34),
    ("GRAVE", 0x35),
    ("GRV", 0x35),
    ("COMMA", 0x36),
    ("COMM", 0x36),
    ("DOT", 0x37),
    ("SLASH", 0x38),
    ("SLSH", 0x38),
    ("CAPS_LOCK", 0x39),
    ("CAPS", 0x39),
    ("CAPSLOCK", 0x39),
    ("F1", 0x3A),
    ("F2", 0x3B),
    ("F3", 0x3C),
    ("F4", 0x3D),
    ("F5", 0x3E),
    ("F6", 0x3F),
    ("F7", 0x40),
    ("F8", 0x41),
    ("F9", 0x42),
    ("F10", 0x43),
    ("F11", 0x44),
    ("F12", 0x45),
    ("PRINT_SCREEN", 0x46),
    ("PSCR", 0x46),
    ("SCROLL_LOCK", 0x47),
    ("SCRL", 0x47),
    ("BRMD", 0x47),
    ("PAUSE", 0x48),
    ("PAUS", 0x48),
    ("BRK", 0x48),
    ("BRMU", 0x48),
    ("INSERT", 0x49),
    ("INS", 0x49),
    ("HOME", 0x4A),
    ("PAGE_UP", 0x4B),
    ("PGUP", 0x4B),
    ("DELETE", 0x4C),
    ("DEL", 0x4C),
    ("END", 0x4D),
    ("PAGE_DOWN", 0x4E),
    ("PGDN", 0x4E),
    ("RIGHT", 0x4F),
    ("RGHT", 0x4F),
    ("LEFT", 0x50),
    ("DOWN", 0x51),
    ("UP", 0x52),
    ("NUM_LOCK", 0x53),
    ("NUM", 0x53),
    ("NUMLOCK", 0x53),
    ("KP_SLASH", 0x54),
    ("PSLS", 0x54),
    ("KP_ASTERISK", 0x55),
    ("PAST", 0x55),
    ("KP_MINUS", 0x56),
    ("PMNS", 0x56),
    ("KP_PLUS", 0x57),
    ("PPLS", 0x57),
    ("KP_ENTER", 0x58),
    ("PENT", 0x58),
    ("KP_1", 0x59),
    ("P1", 0x59),
    ("KP_2", 0x5A),
    ("P2", 0x5A),
    ("KP_3", 0x5B),
    ("P3", 0x5B),
    ("KP_4", 0x5C),
    ("P4", 0x5C),
    ("KP_5", 0x5D),
    ("P5", 0x5D),
    ("KP_6", 0x5E),
    ("P6", 0x5E),
    ("KP_7", 0x5F),
    ("P7", 0x5F),
    ("KP_8", 0x60),
    ("P8", 0x60),
    ("KP_9", 0x61),
    ("P9", 0x61),
    ("KP_0", 0x62),
    ("P0", 0x62),
    ("KP_DOT", 0x63),
    ("PDOT", 0x63),
    ("NONUS_BACKSLASH", 0x64),
    ("NUBS", 0x64),
    ("APPLICATION", 0x65),
    ("APP", 0x65),
    ("KB_POWER", 0x66),
    ("KP_EQUAL", 0x67),
    ("PEQL", 0x67),
    ("F13", 0x68),
    ("F14", 0x69),
    ("F15", 0x6A),
    ("F16", 0x6B),
    ("F17", 0x6C),
    ("F18", 0x6D),
    ("F19", 0x6E),
    ("F20", 0x6F),
    ("F21", 0x70),
    ("F22", 0x71),
    ("F23", 0x72),
    ("F24", 0x73),
    ("EXECUTE", 0x74),
    ("EXEC", 0x74),
    ("HELP", 0x75),
    ("MENU", 0x76),
    ("SELECT", 0x77),
    ("SLCT", 0x77),
    ("STOP", 0x78),
    ("AGAIN", 0x79),
    ("AGIN", 0x79),
    ("UNDO", 0x7A),
    ("CUT", 0x7B),
    ("COPY", 0x7C),
    ("PASTE", 0x7D),
    ("PSTE", 0x7D),
    ("FIND", 0x7E),
    ("KB_MUTE", 0x7F),
    ("KB_VOLUME_UP", 0x80),
    ("KB_VOLUME_DOWN", 0x81),
    ("LOCKING_CAPS_LOCK", 0x82),
    ("LCAP", 0x82),
    ("LOCKING_NUM_LOCK", 0x83),
    ("LNUM", 0x83),
    ("LOCKING_SCROLL_LOCK", 0x84),
    ("LSCR", 0x84),
    ("KP_COMMA", 0x85),
    ("PCMM", 0x85),
    ("KP_EQUAL_AS400", 0x86),
    ("INTERNATIONAL_1", 0x87),
    ("RO", 0x87),
    ("INTERNATIONAL_2", 0x88),
    ("KANA", 0x88),
    ("INTERNATIONAL_3", 0x89),
    ("JYEN", 0x89),
    ("INTERNATIONAL_4", 0x8A),
    ("HENK", 0x8A),
    ("INTERNATIONAL_5", 0x8B),
    ("MHEN", 0x8B),
    ("INTERNATIONAL_6", 0x8C),
    ("INTERNATIONAL_7", 0x8D),
    ("INTERNATIONAL_8", 0x8E),
    ("INTERNATIONAL_9", 0x8F),
    ("LANGUAGE_1", 0x90),
    ("HAEN", 0x90),
    ("LANGUAGE_2", 0x91),
    ("HANJ", 0x91),
    ("LANGUAGE_3", 0x92),
    ("LANGUAGE_4", 0x93),
    ("LANGUAGE_5", 0x94),
    ("LANGUAGE_6", 0x95),
    ("LANGUAGE_7", 0x96),
    ("LANGUAGE_8", 0x97),
    ("LANGUAGE_9", 0x98),
    ("ALTERNATE_ERASE", 0x99),
    ("ERAS", 0x99),
    ("SYSTEM_REQUEST", 0x9A),
    ("SYRQ", 0x9A),
    ("CANCEL", 0x9B),
    ("CNCL", 0x9B),
    ("CLEAR", 0x9C),
    ("CLR", 0x9C),
    ("PRIOR", 0x9D),
    ("PRIR", 0x9D),
    ("RETURN", 0x9E),
    ("RETN", 0x9E),
    ("SEPARATOR", 0x9F),
    ("SEPR", 0x9F),
    ("OUT", 0xA0),
    ("OPER", 0xA1),
    ("CLEAR_AGAIN", 0xA2),
    ("CLAG", 0xA2),
    ("CRSEL", 0xA3),
    ("CRSL", 0xA3),
    ("EXSEL", 0xA4),
    ("EXSL", 0xA4),
    ("MEDIA_EJECT", 0xB0),
    ("EJCT", 0xB0),
    ("MS_WH_LEFT", 0xDB),
    ("WH_L", 0xDB),
    ("MS_WH_RIGHT", 0xDC),
    ("WH_R", 0xDC),
    ("LEFT_CTRL", 0xE0),
    ("LCTL", 0xE0),
    ("LCTRL", 0xE0),
    ("LEFT_SHIFT", 0xE1),
    ("LSFT", 0xE1),
    ("LSHIFT", 0xE1),
    ("LEFT_ALT", 0xE2),
    ("LALT", 0xE2),
    ("LOPT", 0xE2),
    ("LEFT_GUI", 0xE3),
    ("LGUI", 0xE3),
    ("LCMD", 0xE3),
    ("LWIN", 0xE3),
    ("RIGHT_CTRL", 0xE4),
    ("RCTL", 0xE4),
    ("RCTRL", 0xE4),
    ("RIGHT_SHIFT", 0xE5),
    ("RSFT", 0xE5),
    ("RSHIFT", 0xE5),
    ("RIGHT_ALT", 0xE6),
    ("RALT", 0xE6),
    ("ROPT", 0xE6),
    ("ALGR", 0xE6),
    ("RIGHT_GUI", 0xE7),
    ("RGUI", 0xE7),
    ("RCMD", 0xE7),
    ("RWIN", 0xE7),
];

const fn is_valid_basic_hid_code(code: u8) -> bool {
    matches!(code, 0x04..=0xA4 | 0xB0 | 0xDB | 0xDC | 0xE0..=0xE7)
}

/// Resolve an 8-bit HID keycode (`0x04..=0xE7`) from a QMK name, short alias, single char, or hex.
///
/// Rejects 16-bit extended keycodes (`code & 0xFF00 != 0`) and unknown names with [`Error::Validation`].
pub fn resolve_macro_keycode(key: &str) -> Result<u8> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation(
            "macro key name cannot be empty".to_owned(),
        ));
    }

    if let Some(hex_body) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        let code = u16::from_str_radix(hex_body, 16)
            .map_err(|_| Error::Validation(format!("invalid hex keycode '{trimmed}'")))?;
        if code & 0xFF00 != 0 {
            return Err(Error::Validation(format!(
                "16-bit extended keycode '{trimmed}' (0x{code:04x}) is not supported in macros"
            )));
        }
        let byte = u8::try_from(code).unwrap_or(0);
        if is_valid_basic_hid_code(byte) {
            return Ok(byte);
        }
        return Err(Error::Validation(format!(
            "unsupported 8-bit macro keycode '{trimmed}' (0x{byte:02x})"
        )));
    }

    if let Some(code) = match_single_unshifted_char(trimmed) {
        return Ok(code);
    }

    let upper = trimmed.to_ascii_uppercase();
    let normalized = upper.strip_prefix("KC_").unwrap_or(&upper);

    if let Some(&(_, code)) = HID_KEYCODE_TABLE
        .iter()
        .find(|&&(alias, _)| alias == normalized)
    {
        return Ok(code);
    }

    Err(Error::Validation(format!(
        "unknown or unsupported macro key '{trimmed}' (expected 8-bit HID keycode 0x04..=0xE7)"
    )))
}

fn match_single_unshifted_char(key: &str) -> Option<u8> {
    match key {
        "-" => Some(0x2D),
        "=" => Some(0x2E),
        "[" => Some(0x2F),
        "]" => Some(0x30),
        "\\" => Some(0x31),
        ";" => Some(0x33),
        "'" => Some(0x34),
        "`" => Some(0x35),
        "," => Some(0x36),
        "." => Some(0x37),
        "/" => Some(0x38),
        _ => None,
    }
}

/// Format an 8-bit HID keycode as its canonical `KC_*` name or hex fallback.
pub fn format_macro_keycode(keycode: u8) -> String {
    if let Some(&(alias, _)) = HID_KEYCODE_TABLE.iter().find(|&&(_, code)| code == keycode) {
        return format!("KC_{alias}");
    }
    format!("0x{keycode:02x}")
}

fn resolve_ascii_text_char(ch: char) -> Result<(u8, bool)> {
    let entry = match ch {
        'a'..='z' => {
            let offset = u8::try_from(u32::from(ch) - u32::from('a')).unwrap_or(0);
            (0x04 + offset, false)
        }
        'A'..='Z' => {
            let offset = u8::try_from(u32::from(ch) - u32::from('A')).unwrap_or(0);
            (0x04 + offset, true)
        }
        '1'..='9' => {
            let offset = u8::try_from(u32::from(ch) - u32::from('1')).unwrap_or(0);
            (0x1E + offset, false)
        }
        '0' => (0x27, false),
        '!' => (0x1E, true),
        '@' => (0x1F, true),
        '#' => (0x20, true),
        '$' => (0x21, true),
        '%' => (0x22, true),
        '^' => (0x23, true),
        '&' => (0x24, true),
        '*' => (0x25, true),
        '(' => (0x26, true),
        ')' => (0x27, true),
        '\n' => (0x28, false),
        '\t' => (0x2B, false),
        ' ' => (0x2C, false),
        '-' => (0x2D, false),
        '_' => (0x2D, true),
        '=' => (0x2E, false),
        '+' => (0x2E, true),
        '[' => (0x2F, false),
        '{' => (0x2F, true),
        ']' => (0x30, false),
        '}' => (0x30, true),
        '\\' => (0x31, false),
        '|' => (0x31, true),
        ';' => (0x33, false),
        ':' => (0x33, true),
        '\'' => (0x34, false),
        '"' => (0x34, true),
        '`' => (0x35, false),
        '~' => (0x35, true),
        ',' => (0x36, false),
        '<' => (0x36, true),
        '.' => (0x37, false),
        '>' => (0x37, true),
        '/' => (0x38, false),
        '?' => (0x38, true),
        _ => {
            return Err(Error::Validation(format!(
                "unsupported character {ch:?} in macro text step (expected US-ANSI ASCII)"
            )));
        }
    };
    Ok(entry)
}

fn push_action_with_pending_delay(
    actions: &mut Vec<MacroAction>,
    pending_delay: &mut u16,
    delay_ms: u16,
    key_down: bool,
    keycode: u8,
) -> Result<()> {
    let combined_delay = delay_ms
        .checked_add(*pending_delay)
        .ok_or_else(|| Error::Validation("macro action delay_ms exceeds 65535 ms".to_owned()))?;
    *pending_delay = 0;
    actions.push(MacroAction {
        delay_ms: combined_delay,
        key_down,
        keycode,
    });
    Ok(())
}

/// Compile high-level [`MacroStep`] items into validated S4 [`MacroAction`] records.
///
/// Enforces the minimum 2-action rule (`actions.len() >= 2`) and pool limit (`<= 496` actions).
pub fn compile_macro_steps(steps: &[MacroStep]) -> Result<Vec<MacroAction>> {
    let mut actions = Vec::new();
    let mut pending_delay = 0u16;

    for step in steps {
        match step {
            MacroStep::KeyDown { key, delay_ms } => {
                let code = resolve_macro_keycode(key)?;
                push_action_with_pending_delay(
                    &mut actions,
                    &mut pending_delay,
                    *delay_ms,
                    true,
                    code,
                )?;
            }
            MacroStep::KeyUp { key, delay_ms } => {
                let code = resolve_macro_keycode(key)?;
                push_action_with_pending_delay(
                    &mut actions,
                    &mut pending_delay,
                    *delay_ms,
                    false,
                    code,
                )?;
            }
            MacroStep::Tap { key, delay_ms } => {
                let code = resolve_macro_keycode(key)?;
                push_action_with_pending_delay(
                    &mut actions,
                    &mut pending_delay,
                    *delay_ms,
                    true,
                    code,
                )?;
                push_action_with_pending_delay(
                    &mut actions,
                    &mut pending_delay,
                    *delay_ms,
                    false,
                    code,
                )?;
            }
            MacroStep::DelayMs(ms) => {
                if let Some(last) = actions.last_mut() {
                    last.delay_ms = last.delay_ms.checked_add(*ms).ok_or_else(|| {
                        Error::Validation("macro action delay_ms exceeds 65535 ms".to_owned())
                    })?;
                } else {
                    pending_delay = pending_delay.checked_add(*ms).ok_or_else(|| {
                        Error::Validation("macro action delay_ms exceeds 65535 ms".to_owned())
                    })?;
                }
            }
            MacroStep::Text { text, delay_ms } => {
                compile_text_step(&mut actions, &mut pending_delay, text, *delay_ms)?;
            }
        }
    }

    if actions.len() < 2 {
        return Err(Error::Validation(format!(
            "macro must compile to at least 2 actions (got {})",
            actions.len()
        )));
    }
    if actions.len() > MACRO_MAX_ACTIONS {
        return Err(Error::Validation(format!(
            "macro compiles to {} actions, exceeding pool maximum of {MACRO_MAX_ACTIONS}",
            actions.len()
        )));
    }

    Ok(actions)
}

fn compile_text_step(
    actions: &mut Vec<MacroAction>,
    pending_delay: &mut u16,
    text: &str,
    delay_ms: u16,
) -> Result<()> {
    for ch in text.chars() {
        let (code, shifted) = resolve_ascii_text_char(ch)?;
        if shifted {
            push_action_with_pending_delay(
                actions,
                pending_delay,
                delay_ms,
                true,
                KEYCODE_LEFT_SHIFT,
            )?;
        }
        push_action_with_pending_delay(actions, pending_delay, delay_ms, true, code)?;
        push_action_with_pending_delay(actions, pending_delay, delay_ms, false, code)?;
        if shifted {
            push_action_with_pending_delay(
                actions,
                pending_delay,
                delay_ms,
                false,
                KEYCODE_LEFT_SHIFT,
            )?;
        }
    }
    Ok(())
}

/// Parse a `2048`-byte OS-mode macro region (`0xC2`) into active [`MacroSlot`] entries.
pub fn parse_macro_region(bytes: &[u8]) -> Result<Vec<MacroSlot>> {
    if bytes.len() != MACRO_REGION_BYTES {
        return Err(Error::Protocol(format!(
            "macro region must be {MACRO_REGION_BYTES} bytes, got {} bytes",
            bytes.len()
        )));
    }

    let header = bytes
        .get(..MACRO_HEADER_BYTES)
        .ok_or_else(|| Error::Protocol("macro region missing 64-byte pointer header".to_owned()))?;

    let mut slots = Vec::new();
    for (slot_idx, ptr_bytes) in header.chunks_exact(2).enumerate() {
        let [lo, hi] = *ptr_bytes else {
            continue;
        };
        let ptr = usize::from(u16::from_le_bytes([lo, hi]));
        if !(MACRO_POOL_START..MACRO_REGION_BYTES).contains(&ptr)
            || !ptr.is_multiple_of(MACRO_ACTION_BYTES)
        {
            continue;
        }

        let macro_id = u8::try_from(slot_idx)
            .map_err(|_| Error::Protocol(format!("macro_id {slot_idx} exceeds u8")))?;
        if let Some(actions) = parse_slot_actions(bytes, ptr, macro_id)? {
            slots.push(MacroSlot { macro_id, actions });
        }
    }

    Ok(slots)
}

fn parse_slot_actions(
    bytes: &[u8],
    start_ptr: usize,
    macro_id: u8,
) -> Result<Option<Vec<MacroAction>>> {
    let pool_slice = bytes.get(start_ptr..MACRO_REGION_BYTES).ok_or_else(|| {
        Error::Protocol(format!(
            "macro slot {macro_id} pointer {start_ptr} out of bounds"
        ))
    })?;

    let mut actions = Vec::new();
    for raw_rec in pool_slice.chunks_exact(MACRO_ACTION_BYTES) {
        let [delay_lo, delay_hi, flags, keycode] = *raw_rec else {
            continue;
        };
        let is_end = (flags & FLAG_IS_END) != 0;

        if actions.is_empty()
            && (raw_rec == [0x00, 0x00, FLAG_IS_END, 0x00]
                || raw_rec == [0x00, 0x00, 0x00, 0x00]
                || (is_end && keycode == 0))
        {
            return Ok(None);
        }

        actions.push(MacroAction {
            delay_ms: u16::from_le_bytes([delay_lo, delay_hi]),
            key_down: (flags & FLAG_PRESS_DOWN) != 0,
            keycode,
        });

        if is_end {
            return Ok(Some(actions));
        }
    }

    Err(Error::Protocol(format!(
        "macro slot {macro_id} at offset {start_ptr} reached end of region without isEnd flag"
    )))
}

/// Compact and encode [`MacroSlot`] entries into a `2048`-byte S4 macro region (`0xC3`).
///
/// Writes `0x0040` (`64`, or first free pool block) into unused header slots and `[0, 0, 0x80, 0]`
/// at the free sentinel block when pool space remains, then verifies round-trip parsing.
pub fn encode_macro_region(slots: &[MacroSlot]) -> Result<[u8; MACRO_REGION_BYTES]> {
    let (seen, ordered) = validate_and_order_slots(slots)?;

    let mut region = [0u8; MACRO_REGION_BYTES];
    let mut cursor = MACRO_POOL_START;

    for slot in &ordered {
        write_slot_into_region(&mut region, &mut cursor, slot)?;
    }

    let empty_ptr_u16 = write_free_sentinel(&mut region, cursor)?;
    for (slot_idx, &is_used) in seen.iter().enumerate() {
        if !is_used {
            let hdr_off = slot_idx * 2;
            if let Some(hdr_slot) = region.get_mut(hdr_off..hdr_off + 2) {
                hdr_slot.copy_from_slice(&empty_ptr_u16.to_le_bytes());
            }
        }
    }

    let reparsed = parse_macro_region(&region)?;
    let expected: Vec<MacroSlot> = ordered.into_iter().cloned().collect();
    if reparsed != expected {
        return Err(Error::Protocol(
            "encoded macro region failed round-trip verification".to_owned(),
        ));
    }

    Ok(region)
}

fn validate_and_order_slots(slots: &[MacroSlot]) -> Result<([bool; MACRO_SLOTS], Vec<&MacroSlot>)> {
    let mut seen = [false; MACRO_SLOTS];
    let mut total_actions = 0usize;
    let mut ordered: Vec<&MacroSlot> = Vec::with_capacity(slots.len());

    for slot in slots {
        let idx = usize::from(slot.macro_id);
        let Some(flag) = seen.get_mut(idx) else {
            return Err(Error::Validation(format!(
                "macro_id {} out of range (expected 0..={})",
                slot.macro_id,
                MACRO_SLOTS - 1
            )));
        };
        if *flag {
            return Err(Error::Validation(format!(
                "duplicate macro_id {} in macro region",
                slot.macro_id
            )));
        }
        *flag = true;

        if slot.actions.len() < 2 {
            return Err(Error::Validation(format!(
                "macro_id {} must have at least 2 actions (got {})",
                slot.macro_id,
                slot.actions.len()
            )));
        }
        if slot.actions.iter().any(|act| act.keycode == 0) {
            return Err(Error::Validation(format!(
                "macro_id {} contains invalid keycode 0x00",
                slot.macro_id
            )));
        }

        total_actions = total_actions.saturating_add(slot.actions.len());
        ordered.push(slot);
    }

    if total_actions > MACRO_MAX_ACTIONS {
        return Err(Error::Validation(format!(
            "macro pool overflow: {total_actions} actions exceeds maximum {MACRO_MAX_ACTIONS}"
        )));
    }

    ordered.sort_by_key(|slot| slot.macro_id);
    Ok((seen, ordered))
}

fn write_slot_into_region(
    region: &mut [u8; MACRO_REGION_BYTES],
    cursor: &mut usize,
    slot: &MacroSlot,
) -> Result<()> {
    let ptr_u16 = u16::try_from(*cursor)
        .map_err(|_| Error::Validation("macro pool pointer exceeds u16".to_owned()))?;
    let hdr_off = usize::from(slot.macro_id) * 2;
    if let Some(hdr_slot) = region.get_mut(hdr_off..hdr_off + 2) {
        hdr_slot.copy_from_slice(&ptr_u16.to_le_bytes());
    }

    let last_idx = slot.actions.len() - 1;
    for (act_idx, action) in slot.actions.iter().enumerate() {
        let mut flags = if action.key_down { FLAG_PRESS_DOWN } else { 0 };
        if act_idx == last_idx {
            flags |= FLAG_IS_END;
        }
        let [d_lo, d_hi] = action.delay_ms.to_le_bytes();
        if let Some(dst) = region.get_mut(*cursor..*cursor + MACRO_ACTION_BYTES) {
            dst.copy_from_slice(&[d_lo, d_hi, flags, action.keycode]);
        }
        *cursor += MACRO_ACTION_BYTES;
    }
    Ok(())
}

fn write_free_sentinel(region: &mut [u8; MACRO_REGION_BYTES], cursor: usize) -> Result<u16> {
    if cursor + MACRO_ACTION_BYTES <= MACRO_REGION_BYTES {
        if let Some(sentinel) = region.get_mut(cursor..cursor + MACRO_ACTION_BYTES) {
            sentinel.copy_from_slice(&[0x00, 0x00, FLAG_IS_END, 0x00]);
        }
        u16::try_from(cursor)
            .map_err(|_| Error::Validation("macro free sentinel pointer exceeds u16".to_owned()))
    } else {
        Ok(0x0000)
    }
}

/// Scan a `1568`-byte keymap dump (`8` layers x `98` slots) for `[0x77, macro_id]` bindings.
pub fn find_macro_references_in_keymap(
    keymap_bytes: &[u8],
    macro_id: u8,
) -> Result<Vec<MacroKeyReference>> {
    if usize::from(macro_id) >= MACRO_SLOTS {
        return Err(Error::Validation(format!(
            "macro_id {macro_id} out of range (expected 0..={})",
            MACRO_SLOTS - 1
        )));
    }
    if keymap_bytes.len() != KEYMAP_BYTES {
        return Err(Error::Protocol(format!(
            "keymap buffer must be {KEYMAP_BYTES} bytes, got {} bytes",
            keymap_bytes.len()
        )));
    }

    let mut refs = Vec::new();
    for (layer_idx, layer_bytes) in keymap_bytes.chunks_exact(KEYMAP_LAYER_BYTES).enumerate() {
        let layer = u8::try_from(layer_idx)
            .map_err(|_| Error::Protocol(format!("layer index {layer_idx} exceeds u8")))?;
        let layer_name = crate::protocol::keymap::layer_name(layer)
            .map_or_else(|| format!("layer_{layer}"), str::to_owned);
        for (slot_idx, entry) in layer_bytes.chunks_exact(2).enumerate() {
            if let [hi, lo] = *entry
                && hi == MACRO_BIND_HIGH_BYTE
                && lo == macro_id
            {
                let key_index = u8::try_from(slot_idx)
                    .map_err(|_| Error::Protocol(format!("key index {slot_idx} exceeds u8")))?;
                let key_name = crate::protocol::keymap::position_by_index(usize::from(key_index))
                    .map_or_else(|| format!("slot_{key_index}"), |pos| pos.name.to_owned());
                refs.push(MacroKeyReference {
                    layer,
                    layer_name: layer_name.clone(),
                    key_index,
                    key_name,
                });
            }
        }
    }

    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_empty_mode0_sentinel_and_mode1_zero_regions_with_stale_tail_bytes() -> Result<()> {
        // Mode 0 style: 32 x 0x0040 + [0,0,0x80,0] sentinel + stale tail bytes.
        let mut mode0 = [0xAAu8; MACRO_REGION_BYTES];
        if let Some(hdr) = mode0.get_mut(..MACRO_HEADER_BYTES) {
            for ptr in hdr.chunks_exact_mut(2) {
                ptr.copy_from_slice(&64u16.to_le_bytes());
            }
        }
        if let Some(sentinel) = mode0.get_mut(64..68) {
            sentinel.copy_from_slice(&[0x00, 0x00, FLAG_IS_END, 0x00]);
        }
        assert!(parse_macro_region(&mode0)?.is_empty());

        // Mode 1 style: 32 x 0x0000 + stale pool bytes.
        let mut mode1 = [0x55u8; MACRO_REGION_BYTES];
        if let Some(hdr) = mode1.get_mut(..MACRO_HEADER_BYTES) {
            hdr.fill(0x00);
        }
        assert!(parse_macro_region(&mode1)?.is_empty());

        // Active slot stops at isEnd even when stale non-zero bytes follow in the pool.
        let mut with_stale_tail = encode_macro_region(&[MacroSlot {
            macro_id: 2,
            actions: vec![
                MacroAction {
                    delay_ms: 15,
                    key_down: true,
                    keycode: 0x04,
                },
                MacroAction {
                    delay_ms: 20,
                    key_down: false,
                    keycode: 0x04,
                },
            ],
        }])?;
        if let Some(stale) = with_stale_tail.get_mut(76..84) {
            stale.copy_from_slice(&[
                0x10,
                0x00,
                FLAG_PRESS_DOWN,
                0x05,
                0x10,
                0x00,
                FLAG_IS_END,
                0x05,
            ]);
        }
        let parsed = parse_macro_region(&with_stale_tail)?;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed.first().map(|s| s.actions.len()), Some(2));
        Ok(())
    }

    #[test]
    fn encode_empty_region_matches_mode0_sentinel_layout() -> Result<()> {
        let encoded = encode_macro_region(&[])?;
        for idx in 0..MACRO_SLOTS {
            let off = idx * 2;
            assert_eq!(encoded.get(off..off + 2), Some(&64u16.to_le_bytes()[..]));
        }
        assert_eq!(
            encoded.get(64..68),
            Some(&[0x00, 0x00, FLAG_IS_END, 0x00][..])
        );
        assert!(parse_macro_region(&encoded)?.is_empty());
        Ok(())
    }

    #[test]
    fn keycode_resolver_and_step_compiler_enforce_8bit_hid_and_min_two_actions() -> Result<()> {
        assert_eq!(resolve_macro_keycode("KC_A")?, 0x04);
        assert_eq!(resolve_macro_keycode("enter")?, 0x28);
        assert_eq!(resolve_macro_keycode("KC_LOPT")?, 0xE2);
        assert_eq!(resolve_macro_keycode("0xE7")?, 0xE7);

        // Extended 16-bit keycodes and unknown keys must be rejected.
        assert!(matches!(
            resolve_macro_keycode("0x5221"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            resolve_macro_keycode("0x7700"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            resolve_macro_keycode("0x0104"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            resolve_macro_keycode("KC_FN1"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            resolve_macro_keycode("MO(1)"),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            resolve_macro_keycode("0x00"),
            Err(Error::Validation(_))
        ));

        // Minimum 2-action rule: 0 or 1 action rejected.
        assert!(matches!(
            compile_macro_steps(&[]),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            compile_macro_steps(&[MacroStep::KeyDown {
                key: "KC_A".to_owned(),
                delay_ms: 10
            }]),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            compile_macro_steps(&[MacroStep::DelayMs(50)]),
            Err(Error::Validation(_))
        ));

        // Text step compiles uppercase and shifted symbols using LeftShift (0xE1).
        let actions = compile_macro_steps(&[
            MacroStep::Text {
                text: "A!".to_owned(),
                delay_ms: 5,
            },
            MacroStep::DelayMs(25),
        ])?;
        assert_eq!(
            actions,
            vec![
                MacroAction {
                    delay_ms: 5,
                    key_down: true,
                    keycode: 0xE1
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: true,
                    keycode: 0x04
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: false,
                    keycode: 0x04
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: false,
                    keycode: 0xE1
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: true,
                    keycode: 0xE1
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: true,
                    keycode: 0x1E
                },
                MacroAction {
                    delay_ms: 5,
                    key_down: false,
                    keycode: 0x1E
                },
                MacroAction {
                    delay_ms: 30,
                    key_down: false,
                    keycode: 0xE1
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn encode_rejects_invalid_id_duplicate_min_actions_and_pool_overflow() -> Result<()> {
        let two_actions = vec![
            MacroAction {
                delay_ms: 10,
                key_down: true,
                keycode: 0x04,
            },
            MacroAction {
                delay_ms: 10,
                key_down: false,
                keycode: 0x04,
            },
        ];

        assert!(matches!(
            encode_macro_region(&[MacroSlot {
                macro_id: 32,
                actions: two_actions.clone(),
            }]),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            encode_macro_region(&[
                MacroSlot {
                    macro_id: 1,
                    actions: two_actions.clone(),
                },
                MacroSlot {
                    macro_id: 1,
                    actions: two_actions,
                },
            ]),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            encode_macro_region(&[MacroSlot {
                macro_id: 0,
                actions: vec![MacroAction {
                    delay_ms: 10,
                    key_down: true,
                    keycode: 0x04,
                }],
            }]),
            Err(Error::Validation(_))
        ));

        // 496 actions fits exactly; 497 overflows pool.
        let full_actions = vec![
            MacroAction {
                delay_ms: 1,
                key_down: true,
                keycode: 0x04,
            };
            MACRO_MAX_ACTIONS
        ];
        let full_encoded = encode_macro_region(&[MacroSlot {
            macro_id: 0,
            actions: full_actions,
        }])?;
        assert_eq!(
            parse_macro_region(&full_encoded)?
                .first()
                .map(|s| s.actions.len()),
            Some(496)
        );

        let overflow_actions = vec![
            MacroAction {
                delay_ms: 1,
                key_down: true,
                keycode: 0x04,
            };
            MACRO_MAX_ACTIONS + 1
        ];
        assert!(matches!(
            encode_macro_region(&[MacroSlot {
                macro_id: 0,
                actions: overflow_actions,
            }]),
            Err(Error::Validation(_))
        ));
        Ok(())
    }

    #[test]
    fn find_macro_references_scans_1568b_keymap_for_0x77_id() -> Result<()> {
        let mut keymap = vec![0u8; KEYMAP_BYTES];
        // Layer 0 slot 48 -> MACRO(3) [0x77, 0x03]
        if let Some(s) = keymap.get_mut(96..98) {
            s.copy_from_slice(&[0x77, 0x03]);
        }
        // Layer 5 slot 97 -> MACRO(3) [0x77, 0x03]
        let off = 5 * KEYMAP_LAYER_BYTES + 97 * 2;
        if let Some(s) = keymap.get_mut(off..off + 2) {
            s.copy_from_slice(&[0x77, 0x03]);
        }
        // Layer 1 slot 1 -> MACRO(4) [0x77, 0x04] (should not match)
        if let Some(s) = keymap.get_mut(KEYMAP_LAYER_BYTES + 2..KEYMAP_LAYER_BYTES + 4) {
            s.copy_from_slice(&[0x77, 0x04]);
        }

        let refs = find_macro_references_in_keymap(&keymap, 3)?;
        assert_eq!(
            refs,
            vec![
                MacroKeyReference {
                    layer: 0,
                    layer_name: "mac.base".to_owned(),
                    key_index: 48,
                    key_name: "CAPS".to_owned(),
                },
                MacroKeyReference {
                    layer: 5,
                    layer_name: "windows.fn1".to_owned(),
                    key_index: 97,
                    key_name: "KNOB_CW".to_owned(),
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn compile_and_parse_edge_errors_delay_overflow_non_ascii_missing_end_and_bad_ptrs()
    -> Result<()> {
        // DelayMs u16 overflow after action
        assert!(matches!(
            compile_macro_steps(&[
                MacroStep::Tap {
                    key: "A".to_owned(),
                    delay_ms: 40_000,
                },
                MacroStep::DelayMs(30_000),
            ]),
            Err(Error::Validation(ref msg)) if msg.contains("65535")
        ));

        // DelayMs u16 overflow on pending_delay before first action
        assert!(matches!(
            compile_macro_steps(&[
                MacroStep::DelayMs(40_000),
                MacroStep::DelayMs(30_000),
                MacroStep::Tap {
                    key: "A".to_owned(),
                    delay_ms: 10,
                },
            ]),
            Err(Error::Validation(ref msg)) if msg.contains("65535")
        ));

        // Pending delay + action delay_ms overflow
        assert!(matches!(
            compile_macro_steps(&[
                MacroStep::DelayMs(40_000),
                MacroStep::Tap {
                    key: "A".to_owned(),
                    delay_ms: 30_000,
                },
            ]),
            Err(Error::Validation(ref msg)) if msg.contains("65535")
        ));

        // Non-ASCII UTF-8 characters rejected in MacroStep::Text
        for bad_text in ["héllo", "🚀"] {
            assert!(matches!(
                compile_macro_steps(&[MacroStep::Text {
                    text: bad_text.to_owned(),
                    delay_ms: 5,
                }]),
                Err(Error::Validation(ref msg)) if msg.contains("US-ANSI ASCII")
            ));
        }

        // parse_macro_region skips pointers < 64, >= 2048, or not 4-byte aligned
        let mut ptr_region = [0u8; MACRO_REGION_BYTES];
        if let Some(hdr) = ptr_region.get_mut(..6) {
            // slot 0: ptr 63 (< 64), slot 1: ptr 65 (unaligned), slot 2: ptr 2048 (OOB)
            hdr.copy_from_slice(&[63, 0, 65, 0, 0x00, 0x08]);
        }
        assert!(parse_macro_region(&ptr_region)?.is_empty());

        // parse_macro_region fails closed if an active slot reaches end of region without FLAG_IS_END
        let mut missing_end = [0u8; MACRO_REGION_BYTES];
        if let Some(hdr) = missing_end.get_mut(0..2) {
            hdr.copy_from_slice(&2040u16.to_le_bytes());
        }
        if let Some(act1) = missing_end.get_mut(2040..2044) {
            act1.copy_from_slice(&[10, 0, FLAG_PRESS_DOWN, 0x04]);
        }
        if let Some(act2) = missing_end.get_mut(2044..2048) {
            act2.copy_from_slice(&[10, 0, 0x00, 0x04]); // missing FLAG_IS_END
        }
        assert!(matches!(
            parse_macro_region(&missing_end),
            Err(Error::Protocol(ref msg)) if msg.contains("without isEnd flag")
        ));
        Ok(())
    }
}
