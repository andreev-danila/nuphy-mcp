use std::collections::VecDeque;

use crate::error::{Error, Result};
use crate::hid::Transport;
use crate::protocol::{
    Command, HEADER_LEN, MAX_PAYLOAD_LEN, OsMode, REPLY_FLAG, REPORT_LEN, REQUEST_FLAG,
    SECRET_KEY_INDEX, checksum,
};

const KEYMAP_ENTRIES_PER_LAYER: usize = 98;
const KEYMAP_BYTES: usize = 8 * 196;
const MACRO_MODE_BYTES: usize = 2048;
const MACRO_TOTAL_BYTES: usize = 2 * MACRO_MODE_BYTES;
const PER_KEY_RGB_BYTES: usize = 104 * 3;
const APP_DEFINE_BYTES: usize = 944;
const ACCESSORY_ADDR: usize = 168;

/// Authentic 8-layer (`L0..L7`) Air75 V3 FW `2.0.0.7` `0xB1` (`GetDefaultKeys`) factory dump.
#[rustfmt::skip]
const DEFAULT_KEYMAP_LAYERS: [[u16; KEYMAP_ENTRIES_PER_LAYER]; 8] = [
    // Layer 0: Mac Base (`addr = 0..196`)
    [
        0x0029, 0x0069, 0x006a, 0x7e06, 0x7e07, 0x7e08, 0x7e16, 0x00ac, 0x00ae, 0x00ab, 0x00a8, 0x00aa, 0x00a9, 0x7e0b, 0x0049, 0x0000,
        0x0035, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023, 0x0024, 0x0025, 0x0026, 0x0027, 0x002d, 0x002e, 0x002a, 0x0000, 0x004b,
        0x002b, 0x0014, 0x001a, 0x0008, 0x0015, 0x0017, 0x001c, 0x0018, 0x000c, 0x0012, 0x0013, 0x002f, 0x0030, 0x0031, 0x0000, 0x004e,
        0x0039, 0x0004, 0x0016, 0x0007, 0x0009, 0x000a, 0x000b, 0x000d, 0x000e, 0x000f, 0x0033, 0x0034, 0x00a8, 0x0028, 0x0000, 0x004a,
        0x00e1, 0x0000, 0x001d, 0x001b, 0x0006, 0x0019, 0x0005, 0x0011, 0x0010, 0x0036, 0x0037, 0x0038, 0x00e5, 0x0000, 0x0052, 0x004d,
        0x00e0, 0x00e2, 0x00e3, 0x0000, 0x0000, 0x0000, 0x002c, 0x0000, 0x0000, 0x0000, 0x00e7, 0x5221, 0x00e4, 0x0050, 0x0051, 0x004f,
        0x00aa, 0x00a9,
    ],
    // Layer 1: Mac Fn1 (`addr = 196..392`)
    [
        0x0001, 0x003a, 0x003b, 0x003c, 0x003d, 0x003e, 0x003f, 0x0040, 0x0041, 0x0042, 0x0043, 0x0044, 0x0045, 0x7e0a, 0x0001, 0x0000,
        0x0001, 0x7e03, 0x7e04, 0x7e05, 0x7e02, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x7e18, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x7e3b, 0x7e13, 0x7e14, 0x7e15, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x5223, 0x7e19, 0x0001, 0x0001, 0x0001, 0x5222, 0x782a, 0x7829, 0x0001, 0x0001, 0x0000, 0x7827, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x5221, 0x7821, 0x7828, 0x7823,
        0x00aa, 0x00a9,
    ],
    // Layer 2: Mac Fn2 (`addr = 392..588`)
    [
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x7e27, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x7e12, 0x7e11, 0x7e3c, 0x0001, 0x0000, 0x7e0d, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x5222, 0x7e0f, 0x7e0e, 0x7e10,
        0x00aa, 0x00a9,
    ],
    // Layer 3: Mac Fn3 (`addr = 588..784`)
    [
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x7e44, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x7e3d, 0x0001, 0x7e53, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x004b, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x7e54, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x0001, 0x004a, 0x004e, 0x004d,
        0x00aa, 0x00a9,
    ],
    // Layer 4: Windows Base (`addr = 784..980`)
    [
        0x0029, 0x003a, 0x003b, 0x003c, 0x003d, 0x003e, 0x003f, 0x0040, 0x0041, 0x0042, 0x0043, 0x0044, 0x0045, 0x7e0b, 0x0049, 0x0000,
        0x0035, 0x001e, 0x001f, 0x0020, 0x0021, 0x0022, 0x0023, 0x0024, 0x0025, 0x0026, 0x0027, 0x002d, 0x002e, 0x002a, 0x0000, 0x004b,
        0x002b, 0x0014, 0x001a, 0x0008, 0x0015, 0x0017, 0x001c, 0x0018, 0x000c, 0x0012, 0x0013, 0x002f, 0x0030, 0x0031, 0x0000, 0x004e,
        0x0039, 0x0004, 0x0016, 0x0007, 0x0009, 0x000a, 0x000b, 0x000d, 0x000e, 0x000f, 0x0033, 0x0034, 0x00a8, 0x0028, 0x0000, 0x004a,
        0x00e1, 0x0000, 0x001d, 0x001b, 0x0006, 0x0019, 0x0005, 0x0011, 0x0010, 0x0036, 0x0037, 0x0038, 0x00e5, 0x0000, 0x0052, 0x004d,
        0x00e0, 0x00e3, 0x00e2, 0x0000, 0x0000, 0x0000, 0x002c, 0x0000, 0x0000, 0x0000, 0x00e6, 0x5225, 0x00e4, 0x0050, 0x0051, 0x004f,
        0x00aa, 0x00a9,
    ],
    // Layer 5: Windows Fn1 (`addr = 980..1176`)
    [
        0x0001, 0x00be, 0x00bd, 0x003c, 0x003d, 0x003e, 0x003f, 0x00ac, 0x00ae, 0x00ab, 0x00a8, 0x00aa, 0x00a9, 0x7e0a, 0x0001, 0x0000,
        0x0001, 0x7e03, 0x7e04, 0x7e05, 0x7e02, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x7e18, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x7e3b, 0x7e13, 0x7e14, 0x7e15, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x5227, 0x7e19, 0x0001, 0x0001, 0x7e57, 0x5226, 0x782a, 0x7829, 0x0001, 0x0001, 0x0000, 0x7827, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x5225, 0x7821, 0x7828, 0x7823,
        0x00aa, 0x00a9,
    ],
    // Layer 6: Windows Fn2 (`addr = 1176..1372`)
    [
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x7e27, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x7e12, 0x7e11, 0x7e3c, 0x0001, 0x0000, 0x7e0d, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x5222, 0x7e0f, 0x7e0e, 0x7e10,
        0x00aa, 0x00a9,
    ],
    // Layer 7: Windows Fn3 (`addr = 1372..1568`)
    [
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000,
        0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x7e44, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0001, 0x7e3d, 0x0001, 0x7e53, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x00a8, 0x0001, 0x0000, 0x0001,
        0x0001, 0x0000, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0001, 0x0000, 0x004b, 0x0001,
        0x0001, 0x0001, 0x0001, 0x0000, 0x0000, 0x0000, 0x7e54, 0x0000, 0x0000, 0x0000, 0x0001, 0x0001, 0x0001, 0x004a, 0x004e, 0x004d,
        0x00aa, 0x00a9,
    ],
];

/// Faults injectable into [`MockTransport`] for deterministic session and error testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MockFault {
    Timeout,
    BadChecksum,
    WrongFlag(u8),
    WrongCmd(u8),
    KeyInvalidated(u8),
    Disconnected,
    FailAfterChunks(usize),
}

/// Deterministic in-memory virtual NuPhy Air75 V3 S4 keyboard implementing `Transport`.
pub struct MockTransport {
    firmware_bytes: [u8; 6],
    base_bytes: [u8; 6],
    sleep_bytes: [u8; 4],
    app_define: Vec<u8>,
    light_states: [Vec<u8>; 2],
    light_count: u8,
    per_key_rgb: [Vec<u8>; 2],
    keymaps_default: Vec<u8>,
    keymaps_use: Vec<u8>,
    macros: Vec<u8>,
    keyboard_func: [[u8; 4]; 2],
    debug_enable: [u8; 4],
    active_session_key: u8,
    disconnected: bool,
    faults: VecDeque<MockFault>,
    fail_after_remaining: Option<usize>,
    tx_log: Vec<u8>,
    reconnects: usize,
}

impl MockTransport {
    /// Virtual Air75 V3 matching live FW `2.0.0.7` captures in `docs/protocol-s4.md`.
    pub fn fw_2_0_0_7() -> Self {
        let mut app_define = vec![0u8; APP_DEFINE_BYTES];
        if let Some(slot) = app_define.get_mut(ACCESSORY_ADDR) {
            *slot = 0x00; // Knob
        }

        let mut macros = vec![0u8; MACRO_TOTAL_BYTES];
        // Mode 0 header: 32 x 0x0040 pointing to sentinel [0x00, 0x00, 0x80, 0x00] at offset 64.
        if let Some(hdr) = macros.get_mut(..64) {
            for slot in hdr.chunks_exact_mut(2) {
                slot.copy_from_slice(&64u16.to_le_bytes());
            }
        }
        if let Some(sentinel) = macros.get_mut(64..68) {
            sentinel.copy_from_slice(&[0x00, 0x00, 0x80, 0x00]);
        }

        let default_keymaps = Self::seeded_keymaps();
        let use_keymaps = default_keymaps.clone();

        Self {
            firmware_bytes: [0x00, 0x00, 0x02, 0xAA, 0x07, 0x00],
            base_bytes: [0x00, 0x08, 0x04, 0x06, 0x10, 0x82],
            sleep_bytes: [0x01, 0x06, 0x18, 0x04],
            app_define,
            light_states: [
                vec![
                    0x11, 0x19, 0x03, 0x00, 0x00, 0x00, 0x40, 0x00, 0x35, 0x00, 0x28, 0x02, 0x00,
                    0x00, 0x6f, 0x00, 0x33, 0x00, 0xff, 0x00, 0x00, 0x02,
                ],
                vec![
                    0x06, 0x32, 0x02, 0x00, 0x01, 0x00, 0x00, 0x05, 0x80, 0x04, 0x3c, 0x02, 0x01,
                    0x00, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                ],
            ],
            light_count: 104,
            per_key_rgb: [vec![0u8; PER_KEY_RGB_BYTES], vec![0u8; PER_KEY_RGB_BYTES]],
            keymaps_default: default_keymaps,
            keymaps_use: use_keymaps,
            macros,
            keyboard_func: [[0x02, 0x00, 0x00, 0x00]; 2],
            debug_enable: [0x00, 0x4C, 0x01, 0x00],
            active_session_key: 0x00,
            disconnected: false,
            faults: VecDeque::new(),
            fail_after_remaining: None,
            tx_log: Vec::new(),
            reconnects: 0,
        }
    }

    /// Virtual Air75 V3 preset for FW `1.0.14.6` (`17`-byte lighting, Button accessory).
    pub fn fw_1_0_14_6() -> Self {
        let mut mock = Self::fw_2_0_0_7();
        mock.firmware_bytes = [14, 0, 1, 0xAA, 6, 0];
        mock.light_states = [
            vec![
                0x11, 0x19, 0x03, 0x00, 0x00, 0x00, 0x40, 0x00, 0x35, 0x00, 0x28, 0x02, 0x00, 0x00,
                0x6f, 0x00, 0x33,
            ],
            vec![
                0x06, 0x32, 0x02, 0x00, 0x01, 0x00, 0x00, 0x05, 0x80, 0x04, 0x3c, 0x02, 0x01, 0x00,
                0xff, 0x00, 0x00,
            ],
        ];
        if let Some(slot) = mock.app_define.get_mut(ACCESSORY_ADDR) {
            *slot = 0x01; // Button
        }
        mock
    }

    /// Virtual Air75 V3 preset for FW `1.0.16.6` (`17`-byte lighting, per-key RGB, Knob accessory).
    pub fn fw_1_0_16_6() -> Self {
        let mut mock = Self::fw_2_0_0_7();
        mock.firmware_bytes = [16, 0, 1, 0xAA, 6, 0];
        mock.light_states = [
            vec![
                0x11, 0x19, 0x03, 0x00, 0x00, 0x00, 0x40, 0x00, 0x35, 0x00, 0x28, 0x02, 0x00, 0x00,
                0x6f, 0x00, 0x33,
            ],
            vec![
                0x06, 0x32, 0x02, 0x00, 0x01, 0x00, 0x00, 0x05, 0x80, 0x04, 0x3c, 0x02, 0x01, 0x00,
                0xff, 0x00, 0x00,
            ],
        ];
        mock
    }

    /// Configure the active OS mode reported by `GetBase` (`0xA0`), ignoring `OsMode::Unknown`.
    #[must_use]
    pub fn with_os_mode(mut self, mode: OsMode) -> Self {
        self.set_os_mode(mode);
        self
    }

    /// Set the active OS mode reported by `GetBase` (`0xA0`), ignoring `OsMode::Unknown`.
    pub fn set_os_mode(&mut self, mode: OsMode) {
        if let (Ok(handle), Some(slot)) = (mode.known_handle(), self.base_bytes.get_mut(0)) {
            *slot = handle;
        }
    }

    /// Virtual Air75 V3 preset with custom raw `0xA1` firmware bytes (for fail-closed testing).
    pub fn with_raw_firmware(bytes: [u8; 8]) -> Self {
        let mut mock = Self::fw_2_0_0_7();
        let [b0, b1, b2, b3, b4, b5, ..] = bytes;
        mock.firmware_bytes = [b0, b1, b2, b3, b4, b5];
        mock
    }

    /// Seed a pre-existing volatile session key (e.g. `0x11` left by `drive.nuphy.io`).
    #[must_use]
    pub const fn with_initial_session_key(mut self, key: u8) -> Self {
        self.active_session_key = key;
        self
    }

    /// Queue a fault to trigger on upcoming exchanges.
    pub fn push_fault(&mut self, fault: MockFault) {
        self.faults.push_back(fault);
    }

    /// Clear all queued faults and chunk failure counters.
    pub fn clear_faults(&mut self) {
        self.faults.clear();
        self.fail_after_remaining = None;
        self.disconnected = false;
    }

    /// Total frames exchanged so far.
    pub const fn tx_count(&self) -> usize {
        self.tx_log.len()
    }

    /// Command opcodes recorded in exchange order.
    pub fn tx_commands(&self) -> &[u8] {
        &self.tx_log
    }

    /// Number of `reconnect()` calls executed on this transport.
    pub const fn reconnect_count(&self) -> usize {
        self.reconnects
    }

    /// Current volatile XOR key active inside the virtual keyboard.
    pub const fn active_session_key(&self) -> u8 {
        self.active_session_key
    }

    /// Active user keymap bytes (`1568` bytes).
    pub fn keymaps_use(&self) -> &[u8] {
        &self.keymaps_use
    }

    /// Active macro region bytes (`4096` bytes).
    pub fn macros(&self) -> &[u8] {
        &self.macros
    }

    /// Active sleep configuration bytes (`4` bytes).
    pub const fn sleep_bytes(&self) -> [u8; 4] {
        self.sleep_bytes
    }

    /// Active lighting state bytes for `mode` (`0 = Mac, 1 = Windows`).
    pub fn light_state(&self, mode: u8) -> Option<&[u8]> {
        self.light_states.get(usize::from(mode)).map(Vec::as_slice)
    }

    /// Active per-key RGB bytes (`312` bytes) for `mode` (`0 = Mac, 1 = Windows`).
    pub fn per_key_rgb(&self, mode: u8) -> Option<&[u8]> {
        self.per_key_rgb.get(usize::from(mode)).map(Vec::as_slice)
    }

    /// Full `AppDefine` table bytes (`944` bytes).
    pub fn app_define(&self) -> &[u8] {
        &self.app_define
    }

    /// Accessory mode byte at `AppDefine` offset `168` (`0x00 = Knob`, `0x01 = Button`).
    pub fn accessory_byte(&self) -> u8 {
        self.app_define.get(ACCESSORY_ADDR).copied().unwrap_or(0)
    }

    /// Factory default keymap bytes (`1568` bytes).
    pub fn keymaps_default(&self) -> &[u8] {
        &self.keymaps_default
    }

    /// Raw `GetBase` (`0xA0`) response bytes (`6` bytes).
    pub const fn base_bytes(&self) -> [u8; 6] {
        self.base_bytes
    }

    /// Raw `GetFirmwareInfo` (`0xA1`) response bytes (`6` bytes).
    pub const fn firmware_bytes(&self) -> [u8; 6] {
        self.firmware_bytes
    }

    fn seeded_keymaps() -> Vec<u8> {
        let mut buf = Vec::with_capacity(KEYMAP_BYTES);
        for layer in &DEFAULT_KEYMAP_LAYERS {
            for &code in layer {
                buf.extend_from_slice(&code.to_be_bytes());
            }
        }
        buf
    }

    fn check_pre_exchange_faults(&mut self, expected_cmd: u8) -> Result<Option<MockFault>> {
        if self.disconnected {
            return Err(Error::DeviceNotFound);
        }
        if let Some(rem) = self.fail_after_remaining {
            if rem == 0 {
                return Err(Error::Protocol("injected chunk failure".to_owned()));
            }
            self.fail_after_remaining = Some(rem - 1);
        }

        let fault = self.faults.pop_front();
        match fault {
            Some(MockFault::Timeout) => Err(Error::Timeout { cmd: expected_cmd }),
            Some(MockFault::Disconnected) => {
                self.disconnected = true;
                Err(Error::DeviceNotFound)
            }
            Some(MockFault::FailAfterChunks(n)) => {
                if n == 0 {
                    self.fail_after_remaining = Some(0);
                    Err(Error::Protocol("injected chunk failure".to_owned()))
                } else {
                    self.fail_after_remaining = Some(n - 1);
                    Ok(None)
                }
            }
            other => Ok(other),
        }
    }

    fn build_handshake_reply(&mut self, request: &[u8; REPORT_LEN]) -> [u8; REPORT_LEN] {
        let new_key = request
            .get(HEADER_LEN + SECRET_KEY_INDEX)
            .copied()
            .unwrap_or(0);
        self.active_session_key = new_key;

        let mut rep = [0u8; REPORT_LEN];
        if let Some(head) = rep.get_mut(..4) {
            head.copy_from_slice(&[REPLY_FLAG, Command::SetSecretKey.as_u8(), 0x00, 0x00]);
        }
        if let Some(echo_hdr) = rep.get_mut(4..8) {
            echo_hdr.copy_from_slice(&[new_key; 4]);
        }
        if let (Some(dst), Some(src)) = (rep.get_mut(HEADER_LEN..), request.get(HEADER_LEN..)) {
            for (out, &inp) in dst.iter_mut().zip(src.iter()) {
                *out = inp ^ new_key;
            }
        }
        let sum = checksum(&rep);
        if let Some(slot) = rep.get_mut(3) {
            *slot = sum;
        }
        rep
    }

    fn handle_command(
        &mut self,
        cmd: u8,
        req_len: u8,
        addr: u16,
        handle: u8,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        if let Some(data) = self.handle_device_cmd(cmd, addr, handle) {
            return Ok(data);
        }
        if let Some(data) = self.handle_keymap_cmd(cmd, req_len, addr, payload) {
            return Ok(data);
        }
        if let Some(data) = self.handle_lighting_cmd(cmd, req_len, addr, handle, payload)? {
            return Ok(data);
        }
        if let Some(data) = self.handle_settings_cmd(cmd, req_len, addr, handle, payload) {
            return Ok(data);
        }
        if let Some(data) = self.handle_macro_cmd(cmd, req_len, addr, payload) {
            return Ok(data);
        }
        Err(Error::Protocol(format!(
            "unsupported mock S4 command 0x{cmd:02x}"
        )))
    }

    fn handle_device_cmd(&self, cmd: u8, _addr: u16, handle: u8) -> Option<Vec<u8>> {
        if cmd == Command::GetFirmwareInfo.as_u8() {
            return Some(self.firmware_bytes.to_vec());
        }
        if cmd == Command::GetBase.as_u8() {
            return Some(self.base_bytes.to_vec());
        }
        if cmd == Command::GetDongelName.as_u8() {
            return Some(vec![0u8; 20]);
        }
        if cmd == Command::GetKeyboardFunc.as_u8() {
            let idx = usize::from(handle % 2);
            return self.keyboard_func.get(idx).map(|arr| arr.to_vec());
        }
        if cmd == Command::GetDebugEnable.as_u8() {
            return Some(self.debug_enable.to_vec());
        }
        None
    }

    fn handle_keymap_cmd(
        &mut self,
        cmd: u8,
        req_len: u8,
        addr: u16,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        let start = usize::from(addr);
        let len = usize::from(req_len);
        if cmd == Command::GetDefaultKeys.as_u8() {
            return Some(read_region(&self.keymaps_default, start, len));
        }
        if cmd == Command::GetUseKeys.as_u8() {
            return Some(read_region(&self.keymaps_use, start, len));
        }
        if cmd == Command::SetUseKeys.as_u8() {
            write_region(&mut self.keymaps_use, start, payload);
            return Some(Vec::new());
        }
        if cmd == Command::RestoreUseLayers.as_u8() {
            let start_layer = usize::from(addr);
            for offset in 0..payload.len() {
                let layer_idx = start_layer + offset;
                let byte_start = layer_idx * 196;
                if let (Some(dst), Some(src)) = (
                    self.keymaps_use.get_mut(byte_start..byte_start + 196),
                    self.keymaps_default.get(byte_start..byte_start + 196),
                ) {
                    dst.copy_from_slice(src);
                }
            }
            return Some(Vec::new());
        }
        None
    }

    fn handle_lighting_cmd(
        &mut self,
        cmd: u8,
        req_len: u8,
        addr: u16,
        handle: u8,
        payload: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let mode_idx = usize::from(handle != 0);
        if cmd == Command::GetLightCount.as_u8() {
            return Ok(Some(vec![self.light_count]));
        }
        if cmd == Command::GetKeyLightColor.as_u8() {
            let rgb_mode = if handle <= 1 {
                usize::from(handle)
            } else {
                usize::from(self.base_bytes.first().copied().unwrap_or(0) == 1)
            };
            let region = self
                .per_key_rgb
                .get(rgb_mode)
                .map_or(&[][..], Vec::as_slice);
            return Ok(Some(read_region(
                region,
                usize::from(addr),
                usize::from(req_len),
            )));
        }
        if cmd == Command::GetLightState.as_u8() {
            let _ = (req_len, addr);
            let Some(state) = self.light_states.get(mode_idx) else {
                return Ok(None);
            };
            return Ok(Some(state.clone()));
        }
        if cmd == Command::SetLightState.as_u8() {
            if let Some(state) = self.light_states.get_mut(mode_idx) {
                write_region(state, usize::from(addr), payload);
            }
            return Ok(Some(Vec::new()));
        }
        if cmd == Command::SetSignalColor.as_u8() {
            if handle > 1 {
                return Err(Error::Protocol(format!(
                    "invalid SetSignalColor handle {handle} (expected 0 or 1)"
                )));
            }
            if let Some(rgb_buf) = self.per_key_rgb.get_mut(usize::from(handle)) {
                for tuple in payload.chunks_exact(4) {
                    if let [led_idx, r, g, b] = *tuple {
                        let offset = usize::from(led_idx) * 3;
                        if let Some(dst) = rgb_buf.get_mut(offset..offset + 3) {
                            dst.copy_from_slice(&[r, g, b]);
                        }
                    }
                }
            }
            return Ok(Some(Vec::new()));
        }
        Ok(None)
    }

    fn handle_settings_cmd(
        &mut self,
        cmd: u8,
        req_len: u8,
        addr: u16,
        handle: u8,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        if cmd == Command::GetSleepInfo.as_u8() {
            return Some(self.sleep_bytes.to_vec());
        }
        if cmd == Command::SetSleepCfg.as_u8() {
            let count = payload.len().min(self.sleep_bytes.len());
            if let (Some(dst), Some(src)) =
                (self.sleep_bytes.get_mut(..count), payload.get(..count))
            {
                dst.copy_from_slice(src);
            }
            return Some(Vec::new());
        }
        if cmd == Command::GetAppDefineSize.as_u8() {
            let size = u16::try_from(self.app_define.len()).unwrap_or(u16::MAX);
            return Some(size.to_be_bytes().to_vec());
        }
        if cmd == Command::GetAppDefine.as_u8() {
            let start = usize::from(addr);
            if start >= self.app_define.len() {
                return Some(Vec::new());
            }
            let count = usize::from(req_len).min(self.app_define.len() - start);
            return Some(
                self.app_define
                    .get(start..start + count)
                    .unwrap_or(&[])
                    .to_vec(),
            );
        }
        if cmd == Command::SetAppDefine.as_u8() {
            write_region(&mut self.app_define, usize::from(addr), payload);
            return Some(Vec::new());
        }
        if cmd == Command::SetKeyboardFunc.as_u8() {
            let idx = usize::from(handle % 2);
            if let Some(dst) = self.keyboard_func.get_mut(idx) {
                let count = payload.len().min(dst.len());
                if let (Some(d), Some(s)) = (dst.get_mut(..count), payload.get(..count)) {
                    d.copy_from_slice(s);
                }
            }
            return Some(Vec::new());
        }
        None
    }

    fn handle_macro_cmd(
        &mut self,
        cmd: u8,
        req_len: u8,
        addr: u16,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        if cmd == Command::GetMacro.as_u8() {
            return Some(read_region(
                &self.macros,
                usize::from(addr),
                usize::from(req_len),
            ));
        }
        if cmd == Command::SetMacro.as_u8() {
            write_region(&mut self.macros, usize::from(addr), payload);
            return Some(Vec::new());
        }
        None
    }

    fn apply_post_fault(rep: &mut [u8; REPORT_LEN], fault: Option<&MockFault>) {
        match fault {
            Some(MockFault::BadChecksum) => {
                if let Some(slot) = rep.get_mut(3) {
                    *slot ^= 0xFF;
                }
            }
            Some(MockFault::WrongFlag(flag)) => {
                if let Some(slot) = rep.get_mut(0) {
                    *slot = *flag;
                }
            }
            Some(MockFault::WrongCmd(cmd)) => {
                if let Some(slot) = rep.get_mut(1) {
                    *slot = *cmd;
                }
            }
            Some(MockFault::KeyInvalidated(_)) => {
                // Corrupt checksum so host detects session key invalidation cleanly.
                if let Some(slot) = rep.get_mut(3) {
                    *slot ^= 0x55;
                }
            }
            _ => {}
        }
    }
}

impl Transport for MockTransport {
    fn exchange(
        &mut self,
        request: &[u8; REPORT_LEN],
        expected_cmd: u8,
    ) -> Result<[u8; REPORT_LEN]> {
        let [
            flag,
            cmd,
            _,
            packet_sum,
            raw_len,
            raw_addr_lo,
            raw_addr_hi,
            raw_handle,
            raw_body @ ..,
        ] = request;

        if *flag != REQUEST_FLAG {
            return Err(Error::Protocol(format!(
                "mock received invalid request flag 0x{flag:02x}"
            )));
        }
        if *cmd != expected_cmd {
            return Err(Error::Protocol(format!(
                "mock command mismatch: req 0x{cmd:02x}, expected 0x{expected_cmd:02x}"
            )));
        }
        if *packet_sum != checksum(request) {
            return Err(Error::Protocol(
                "mock received bad request checksum".to_owned(),
            ));
        }

        let fault = self.check_pre_exchange_faults(expected_cmd)?;
        if let Some(MockFault::KeyInvalidated(new_key)) = fault {
            self.active_session_key = new_key;
        }

        self.tx_log.push(*cmd);

        if *cmd == Command::SetSecretKey.as_u8() {
            let mut rep = self.build_handshake_reply(request);
            Self::apply_post_fault(&mut rep, fault.as_ref());
            return Ok(rep);
        }

        let key = self.active_session_key;
        let req_len = *raw_len ^ key;
        let addr = u16::from_le_bytes([*raw_addr_lo ^ key, *raw_addr_hi ^ key]);
        let handle = *raw_handle ^ key;

        let payload_len = usize::from(req_len).min(MAX_PAYLOAD_LEN);
        let plain_payload: Vec<u8> = raw_body
            .iter()
            .take(payload_len)
            .map(|&b| b ^ key)
            .collect();

        let actual_data = self.handle_command(*cmd, req_len, addr, handle, &plain_payload)?;

        let mut rep = [0u8; REPORT_LEN];
        if let Some(head) = rep.get_mut(..4) {
            head.copy_from_slice(&[REPLY_FLAG, *cmd, 0x00, 0x00]);
        }
        // Hardware echoes req[4..8] verbatim on normal commands.
        if let (Some(dst), Some(src)) = (rep.get_mut(4..8), request.get(4..8)) {
            dst.copy_from_slice(src);
        }
        // Hardware XORs ONLY rep[8..8 + actual_len], leaving trailing bytes 0x00.
        let copy_len = actual_data.len().min(MAX_PAYLOAD_LEN);
        if let (Some(dst), Some(src)) = (
            rep.get_mut(HEADER_LEN..HEADER_LEN + copy_len),
            actual_data.get(..copy_len),
        ) {
            for (out, &inp) in dst.iter_mut().zip(src.iter()) {
                *out = inp ^ key;
            }
        }
        let sum = checksum(&rep);
        if let Some(slot) = rep.get_mut(3) {
            *slot = sum;
        }
        Self::apply_post_fault(&mut rep, fault.as_ref());
        Ok(rep)
    }

    fn reconnect(&mut self) -> Result<()> {
        self.disconnected = false;
        self.reconnects += 1;
        Ok(())
    }
}

fn read_region(region: &[u8], start: usize, len: usize) -> Vec<u8> {
    if start >= region.len() {
        return vec![0u8; len.min(MAX_PAYLOAD_LEN)];
    }
    let count = len.min(MAX_PAYLOAD_LEN).min(region.len() - start);
    region.get(start..start + count).unwrap_or(&[]).to_vec()
}

fn write_region(region: &mut [u8], start: usize, payload: &[u8]) {
    if start >= region.len() {
        return;
    }
    let count = payload.len().min(region.len() - start);
    if let (Some(dst), Some(src)) = (region.get_mut(start..start + count), payload.get(..count)) {
        dst.copy_from_slice(src);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{encode_request, to_hex};

    #[test]
    fn mock_matches_fw_2_0_0_7_pre_handshake_0x11_traces() -> Result<()> {
        let mut mock = MockTransport::fw_2_0_0_7().with_initial_session_key(0x11);

        let request_a1 = encode_request(Command::GetFirmwareInfo.as_u8(), 8, 0, 0, &[], 0x00)?;
        let reply_a1 = mock.exchange(&request_a1, Command::GetFirmwareInfo.as_u8())?;
        assert_eq!(
            to_hex(reply_a1.get(..16).unwrap_or(&[])),
            "aa a1 00 1f 08 00 00 00 11 11 13 bb 16 11 00 00"
        );

        let request_fb = encode_request(Command::GetAppDefine.as_u8(), 1, 168, 0, &[], 0x00)?;
        let reply_fb = mock.exchange(&request_fb, Command::GetAppDefine.as_u8())?;
        assert_eq!(
            to_hex(reply_fb.get(..16).unwrap_or(&[])),
            "aa fb 00 a9 01 a8 00 00 00 00 00 00 00 00 00 00"
        );
        Ok(())
    }

    #[test]
    fn mock_matches_fw_2_0_0_7_pre_ee_0xd5_trace() -> Result<()> {
        let mut mock = MockTransport::fw_2_0_0_7().with_initial_session_key(0x11);
        let request = encode_request(Command::GetLightState.as_u8(), 22, 0, 0, &[], 0x00)?;
        let reply = mock.exchange(&request, Command::GetLightState.as_u8())?;
        assert_eq!(
            to_hex(reply.get(..32).unwrap_or(&[])),
            "aa d5 00 26 16 00 00 00 17 23 13 11 10 11 11 14 91 15 2d 13 10 11 ee 11 11 11 11 11 11 11 00 00"
        );
        Ok(())
    }

    #[test]
    fn fw_1_0_16_6_preset_and_inspection_getters_match_spec() {
        let mock = MockTransport::fw_1_0_16_6();
        assert_eq!(mock.firmware_bytes(), [16, 0, 1, 0xAA, 6, 0]);
        assert_eq!(mock.base_bytes(), [0, 8, 4, 6, 16, 0x82]);
        assert_eq!(mock.sleep_bytes(), [1, 6, 24, 4]);
        assert_eq!(mock.app_define().len(), 944);
        assert_eq!(mock.accessory_byte(), 0x00);
        assert_eq!(mock.light_state(0).map(<[u8]>::len), Some(17));
        assert_eq!(mock.light_state(1).map(<[u8]>::len), Some(17));
        assert_eq!(mock.light_state(2), None);
        assert_eq!(mock.per_key_rgb(0).map(<[u8]>::len), Some(312));
        assert_eq!(mock.per_key_rgb(1).map(<[u8]>::len), Some(312));
        assert_eq!(mock.per_key_rgb(2), None);
        assert_eq!(mock.keymaps_default().len(), 1568);
        assert_eq!(mock.keymaps_use().len(), 1568);
    }

    #[test]
    fn os_mode_builder_and_setter_reject_unknown_safely() {
        let mut mock = MockTransport::fw_2_0_0_7().with_os_mode(OsMode::Windows);
        assert_eq!(mock.base_bytes().first().copied(), Some(1));

        mock.set_os_mode(OsMode::Unknown(0x55));
        assert_eq!(mock.base_bytes().first().copied(), Some(1));

        mock.set_os_mode(OsMode::Mac);
        assert_eq!(mock.base_bytes().first().copied(), Some(0));
    }

    #[test]
    fn seeded_keymaps_cover_all_8_layers_with_authentic_defaults() -> Result<()> {
        let mut mock = MockTransport::fw_2_0_0_7();
        let defaults = mock.keymaps_default().to_vec();
        assert_eq!(defaults.len(), 1568);

        let read_u16 = |layer: usize, idx: usize| -> Option<u16> {
            let off = layer * 196 + idx * 2;
            let b0 = *defaults.get(off)?;
            let b1 = *defaults.get(off + 1)?;
            Some(u16::from_be_bytes([b0, b1]))
        };

        // Spot checks across all 8 layers from catalogs.md §3.
        assert_eq!(read_u16(0, 48), Some(0x0039));
        assert_eq!(read_u16(0, 60), Some(0x00a8));
        assert_eq!(read_u16(0, 91), Some(0x5221));
        assert_eq!(read_u16(0, 96), Some(0x00aa));
        assert_eq!(read_u16(0, 97), Some(0x00a9));
        assert_eq!(read_u16(1, 67), Some(0x5223));
        assert_eq!(read_u16(2, 51), Some(0x7e27));
        assert_eq!(read_u16(3, 86), Some(0x7e54));
        assert_eq!(read_u16(4, 1), Some(0x003a));
        assert_eq!(read_u16(4, 91), Some(0x5225));
        assert_eq!(read_u16(5, 1), Some(0x00be));
        assert_eq!(read_u16(5, 71), Some(0x7e57));
        assert_eq!(read_u16(6, 92), Some(0x5222));
        assert_eq!(read_u16(7, 35), Some(0x7e44));

        // All 12 unused matrix gaps must be 0x0000 across all 8 layers.
        let gaps = [15, 30, 46, 62, 65, 77, 83, 84, 85, 87, 88, 89];
        for layer in 0..8 {
            for &gap in &gaps {
                assert_eq!(read_u16(layer, gap), Some(0x0000));
            }
        }

        // Write + RestoreUseLayers (0xB4) restores modified layer back to defaults.
        let write_req = encode_request(
            Command::SetUseKeys.as_u8(),
            2,
            196 + 2 * 67,
            0,
            &[0x00, 0x04],
            0,
        )?;
        let _ = mock.exchange(&write_req, Command::SetUseKeys.as_u8())?;
        assert_ne!(mock.keymaps_use(), mock.keymaps_default());

        let reset_req = encode_request(Command::RestoreUseLayers.as_u8(), 1, 1, 0, &[0x00], 0)?;
        let _ = mock.exchange(&reset_req, Command::RestoreUseLayers.as_u8())?;
        assert_eq!(mock.keymaps_use(), mock.keymaps_default());
        Ok(())
    }

    #[test]
    fn get_light_state_returns_full_schema_and_routes_by_handle() -> Result<()> {
        let mut mock_2007 = MockTransport::fw_2_0_0_7();
        let mac_request = encode_request(Command::GetLightState.as_u8(), 22, 0, 0, &[], 0)?;
        let mac_reply = crate::protocol::decode_reply(
            &mock_2007.exchange(&mac_request, Command::GetLightState.as_u8())?,
            Command::GetLightState.as_u8(),
            0,
        )?;
        assert_eq!(mac_reply.data.len(), 22);
        assert_eq!(mac_reply.data.first().copied(), Some(0x11));

        let win_request = encode_request(Command::GetLightState.as_u8(), 22, 0, 1, &[], 0)?;
        let win_reply = crate::protocol::decode_reply(
            &mock_2007.exchange(&win_request, Command::GetLightState.as_u8())?,
            Command::GetLightState.as_u8(),
            0,
        )?;
        assert_eq!(win_reply.data.len(), 22);
        assert_eq!(win_reply.data.first().copied(), Some(0x06));

        for mut legacy_mock in [MockTransport::fw_1_0_14_6(), MockTransport::fw_1_0_16_6()] {
            let legacy_mac_request =
                encode_request(Command::GetLightState.as_u8(), 17, 0, 0, &[], 0)?;
            let legacy_mac_reply = crate::protocol::decode_reply(
                &legacy_mock.exchange(&legacy_mac_request, Command::GetLightState.as_u8())?,
                Command::GetLightState.as_u8(),
                0,
            )?;
            assert_eq!(legacy_mac_reply.data.len(), 17);
            assert_eq!(legacy_mac_reply.data.first().copied(), Some(0x11));

            let legacy_win_request =
                encode_request(Command::GetLightState.as_u8(), 17, 0, 1, &[], 0)?;
            let legacy_win_reply = crate::protocol::decode_reply(
                &legacy_mock.exchange(&legacy_win_request, Command::GetLightState.as_u8())?,
                Command::GetLightState.as_u8(),
                0,
            )?;
            assert_eq!(legacy_win_reply.data.len(), 17);
            assert_eq!(legacy_win_reply.data.first().copied(), Some(0x06));
        }
        Ok(())
    }

    #[test]
    fn per_key_rgb_separates_modes_and_rejects_invalid_write_handle() -> Result<()> {
        let mut mock = MockTransport::fw_2_0_0_7().with_os_mode(OsMode::Windows);

        let write_mac = encode_request(
            Command::SetSignalColor.as_u8(),
            4,
            0,
            0,
            &[0, 0x11, 0x22, 0x33],
            0,
        )?;
        let _ = mock.exchange(&write_mac, Command::SetSignalColor.as_u8())?;

        let write_win = encode_request(
            Command::SetSignalColor.as_u8(),
            4,
            0,
            1,
            &[0, 0xAA, 0xBB, 0xCC],
            0,
        )?;
        let _ = mock.exchange(&write_win, Command::SetSignalColor.as_u8())?;

        assert_eq!(
            mock.per_key_rgb(0).and_then(|s| s.get(..3)),
            Some([0x11, 0x22, 0x33].as_slice())
        );
        assert_eq!(
            mock.per_key_rgb(1).and_then(|s| s.get(..3)),
            Some([0xAA, 0xBB, 0xCC].as_slice())
        );

        // Reading with handle=0 returns Mac, handle=1 returns Windows, handle>1 falls back to active mode (Windows).
        let read_mac = encode_request(Command::GetKeyLightColor.as_u8(), 3, 0, 0, &[], 0)?;
        let rep_mac = crate::protocol::decode_reply(
            &mock.exchange(&read_mac, Command::GetKeyLightColor.as_u8())?,
            Command::GetKeyLightColor.as_u8(),
            0,
        )?;
        assert_eq!(rep_mac.data, vec![0x11, 0x22, 0x33]);

        let read_fallback = encode_request(Command::GetKeyLightColor.as_u8(), 3, 0, 2, &[], 0)?;
        let rep_fallback = crate::protocol::decode_reply(
            &mock.exchange(&read_fallback, Command::GetKeyLightColor.as_u8())?,
            Command::GetKeyLightColor.as_u8(),
            0,
        )?;
        assert_eq!(rep_fallback.data, vec![0xAA, 0xBB, 0xCC]);

        let write_bad = encode_request(
            Command::SetSignalColor.as_u8(),
            4,
            0,
            2,
            &[0, 0x01, 0x02, 0x03],
            0,
        )?;
        assert!(matches!(
            mock.exchange(&write_bad, Command::SetSignalColor.as_u8()),
            Err(Error::Protocol(_))
        ));
        Ok(())
    }
}
