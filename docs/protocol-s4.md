# NuPhy IO S4 Protocol Specification — Air75 V3

This document describes the S4 USB HID wire protocol implemented by `nuphy-mcp`, verified against a NuPhy Air75 V3 running firmware **`2.0.0.7`** and cross-checked with `drive.nuphy.io` (`main.b3fb29e0.js` and lazy chunks).

> **Scope note:** Read opcodes, framing, `0xEE` handshake, XOR rules, and reversible write opcodes (`0xB3`, `0xB4`, `0xC3`, `0xD6`, `0xD8`, `0xF5`, `0xFC`) have been verified live against FW `2.0.0.7` hardware.

---

## 1. Device & HID Transport Baseline

| Property | Locked Value | Notes |
|---|---|---|
| Device | NuPhy Air75 V3 | Wired USB HID mode |
| Vendor ID (`VID`) | `0x19F5` | NuPhy |
| Product ID (`PID`) | `0x1028` | Air75 V3 |
| Control `usage_page` | `0x0001` | Generic Desktop |
| Control `usage` | `0x0000` | Raw 64-byte vendor/control channel |
| USB Interface | `interface_number = 3` | Control raw HID interface (`macOS IOKit` / `Linux hidraw`) |
| macOS HID Backend | `hidapi` with `macos-shared-device` | Shared open (`IOHIDDeviceOpen` without seize); requires no root and no Input Monitoring prompt |
| Verified Firmware | **`2.0.0.7`** | Also supports 17-byte lighting schema on earlier `1.0.x` firmware |
| Logical Report Size | `64` bytes | `REPORT_LEN = 64`, `HEADER_LEN = 8`, `MAX_PAYLOAD_LEN = 56` |

### USB HID Write / Read Mechanics
- **Outgoing write (`hidapi`)**: Prepend Report ID `0x00` to the 64-byte frame, producing a 65-byte write buffer `[0x00, req[0..64]]`. Short writes (`< 64` bytes) are protocol errors.
- **Pending input drain**: Before issuing a request, drain up to 8 stale input reports with a short timeout (e.g. `5 ms`) so asynchronous key/event packets do not desync command matching.
- **Incoming read**: Read 64-byte reports until `rep[0] == 0xAA && rep[1] == expected_cmd` within the command timeout (`1000 ms`). Non-64-byte or mismatched reports are ignored until timeout (`Error::Timeout`).
- **Concurrency invariant**: All HID exchanges MUST be serialized by a single-writer `Mutex`-guarded `HidSession` so concurrent MCP requests never interleave 64-byte request/reply pairs.

---

## 2. 64-Byte S4 Framing, Checksum, `0xEE` Handshake & Exact Hardware XOR Rules

### 2.1 Frame Byte Layout (`raw[0..64]`)

#### Request Frame (`0x55`, Host -> Keyboard)

| Byte Offset | Field | Value / Encoding |
|---|---|---|
| `0` | `flag` | `0x55` (`REQUEST_FLAG`) |
| `1` | `cmd` | S4 command opcode (e.g. `0xA1`, `0xD5`, `0xEE`) |
| `2` | `reserved` | `0x00` (plaintext; never carries `session_key`) |
| `3` | `checksum` | `wrapping_sum(raw[4..64])` (computed **after** XORing `raw[4..64]`) |
| `4` | `len` | `plaintext_len ^ session_key` (`0..=56`) |
| `5` | `addr_lo` | `(addr & 0xFF) ^ session_key` (little-endian `u16` low byte) |
| `6` | `addr_hi` | `(addr >> 8) ^ session_key` (little-endian `u16` high byte) |
| `7` | `handle` | `handle ^ session_key` (OS profile / sub-handle, e.g. `0=Mac`, `1=Windows`) |
| `8..64` | `payload[0..56]` | `(plaintext_payload_zero_padded_to_56) ^ session_key` |

#### Reply Frame (`0xAA`, Keyboard -> Host)

| Byte Offset | Field | Hardware Behavior (`2.0.0.7`) |
|---|---|---|
| `0` | `flag` | `0xAA` (`REPLY_FLAG`) |
| `1` | `cmd` | Echoed command opcode |
| `2` | `reserved` | `0x00` |
| `3` | `checksum` | `wrapping_sum(raw[4..64])` |
| `4..8` | `len, addr_lo, addr_hi, handle` | **Normal commands:** echoed **verbatim** from `req[4..8]`.<br>**`0xEE` only:** `[key, key, key, key]` (`[0, 0, 0, 0] ^ key`). |
| `8..8+actual_len` | `data` | `plaintext_data ^ fw_secret_key` |
| `8+actual_len..64` | `padding` | `0x00` (**NOT** XORed by firmware) |

### 2.2 Checksum Definition

For both requests and replies, byte `3` is the 8-bit wrapping sum of bytes `4..64` as transmitted on the wire:

```rust
fn checksum(frame: &[u8; 64]) -> u8 {
    frame[4..64].iter().fold(0u8, |acc, &b| acc.wrapping_add(b))
}
```

Any reply with `raw[0] != 0xAA`, `raw[1] != expected_cmd`, or `raw[3] != checksum(raw)` MUST be rejected with `Error::Protocol`.

### 2.3 `0xEE` (`SetSecretKey`) Handshake

The S4 session key is **volatile in keyboard RAM** and persists across disconnects/processes until power-cycle or another `0xEE` call (including from `drive.nuphy.io` in a browser).

- **Request (`0xEE`)**:
  - Encoded with `session_key = 0x00` (`raw[4..8] = [0x00, 0x00, 0x00, 0x00]`, i.e. `len = 0, addr = 0, handle = 0`).
  - `raw[8..64]` carries a 56-byte payload where `payload[20]` (`frame[28]`) is the new `secret_key`.
  - **Host convention (`drive.nuphy.io` module `36937`)**: generate 56 random/patterned bytes, set `key = payload[20] || 0xAA` (avoiding `0x00`), and store `frame[28] = key`.
  - **FW `2.0.0.7` behavior (verified live)**: firmware accepts `key = 0x00` directly as plaintext mode (it does **not** coerce `0x00` to `0xAA` internally) and accepts any `0x01..=0xFF` as the active XOR mask.
- **Reply (`0xEE`)**:
  - `rep[0..4] = [0xAA, 0xEE, 0x00, checksum]`
  - `rep[4..8] = [key, key, key, key]` (`[0, 0, 0, 0] ^ key`)
  - `rep[8..64] = req_payload[0..56] ^ key` (so `rep[28] == key ^ key == 0x00`).
- **Session requirement**: `HidSession` MUST execute `0xEE` on connection initialization before issuing domain commands, and re-negotiate `0xEE` once on checksum/header mismatch or reconnect.

### 2.4 Exact Hardware Reply XOR Rules & Short-Data Caveat

Live mismatched-key experiments (`req_key = 0x00` with `fw_key = 0x11`, and `req_key = 0x5A` after `0xEE(0x00)`) established three exact hardware rules that `src/protocol/frame.rs` and `MockTransport` MUST implement identically:

1. **`rep[4..8]` echoes `req[4..8]` verbatim** on all non-`0xEE` commands:
   - Firmware XOR-decrypts `req[4..8]` internally using its own `fw_secret_key` to interpret `(len, addr, handle)`, then copies the **raw incoming bytes** `req[4..8]` back into `rep[4..8]`.
   - Consequently, `rep[4..8] ^ host_session_key` recovers `(len, addr_lo, addr_hi, handle)` **only when `host_session_key == fw_secret_key`**.
   - If `host_session_key != fw_secret_key`, firmware misinterprets `addr` and `handle` (for example, `req[7] = 0x00` with `fw_key = 0x11` evaluates `handle = 0x11 != 0`, returning Windows profile `1` on `0xD5`).
2. **Firmware XORs ONLY `rep[8..8 + actual_len]`**:
   - Trailing unused bytes `rep[8 + actual_len..64]` remain `0x00` (plaintext zero), NOT `0x00 ^ fw_secret_key`.
   - If a host requests `len = 8` on a command whose actual response is shorter — e.g. `0xA1` (`6` bytes), `0xA0` (`6` bytes), `0xD1` (`1` byte), or `0xFA` (`2` bytes) — then XOR-decrypting all `len` bytes with a non-zero `session_key` turns the trailing `0x00` bytes into `session_key` (e.g. `0x5A`).
   - **Mandatory parser rule**: Domain parsers MUST slice exact fixed field lengths (`6`B for `0xA1`/`0xA0`, `1`B for `0xD1`, `2`B for `0xFA`, `4`B for `0xF3`/`0xE1`, `1`B for `0xFB@168`, `17`B or `22`B for `0xD5`) and ignore trailing padding bytes. Where supported, requests should also use exact lengths (`len = 1` for `0xD1`, `len = 6` or `8` for `0xA0`/`0xA1`).
3. **Out-of-bounds `0xFB` leaves payload zero**:
   - Reading `0xFB` (`GetAppDefine`) with decoded `addr >= 944` (`GetAppDefineSize = 0x03B0`) produces `rep[8..64] = 0x00` un-XORed (verified when `req_key = 0x00`, `fw_key = 0x11`, `addr = 0x00a8 ^ 0x1111 = 0x11b9 = 4537 >= 944`).

### 2.5 Chunking Rules (`56`-Byte Standard vs `54`-Byte Per-Key RGB)

| Transfer Type | Opcodes | Chunk Size | Addressing / Packing |
|---|---|---|---|
| Standard chunked R/W | `0xB1`, `0xB2`, `0xB3`, `0xC2`, `0xC3`, `0xB5`–`0xBD` | Up to `56` bytes (`MAX_PAYLOAD_LEN`) | Sequential frames advancing `addr` by chunk length (`0, 56, 112, ...`). Fail closed if any chunk fails or returns fewer bytes than requested. |
| Per-key RGB read | `0xD2` (`GetKeyLightColor`) | `54` bytes (`18` LEDs × `3`B RGB) | `312` bytes total (`104 × 3`) across `6` chunks: `54, 54, 54, 54, 54, 42` (`addr = 0, 54, 108, 162, 216, 270`), keeping RGB triplets aligned. |
| Per-key RGB write | `0xD8` (`SetSignalColor`) | Up to `56` bytes (`<= 14` tuples × `4`B) | `addr = 0`, `handle = mode` (`0=Mac, 1=Win`); packed `[led_idx, R, G, B, ...]` tuples. |

---

## 3. Complete S4 Opcode Table & Firmware Capability Matrix

### 3.1 S4 Opcode Table

| Opcode | Name | Dir | Addressing / Handle | FW `2.0.0.7` Status | Notes |
|---|---|---|---|---|---|
| `0x2F` | `GetDongelName` | R | `addr=0, len=20` | Verified live (`20 × 0x00`) | Empty in wired USB mode (used on 2.4GHz dongle) |
| `0xA0` | `GetBase` | R | `addr=0, len=8` (`6`B active) | **Verified live** | Returns `00 08 04 06 10 82` |
| `0xA1` | `GetFirmwareInfo` | R | `addr=0, len=8` (`6`B active) | **Verified live** | Returns `00 00 02 aa 07 00` (`2.0.0.7`) |
| `0xB1` | `GetDefaultKeys` | R | `addr = layer*196 + off`, `<=56`B | **Verified live** | `8` layers × `196`B = `1568`B |
| `0xB2` | `GetUseKeys` | R | `addr = layer*196 + off`, `<=56`B | **Verified live** | `8` layers × `196`B = `1568`B |
| `0xB3` | `SetUseKeys` | W | `addr = layer*196 + 2*idx`, `<=56`B | Documented (JS) | Writes 2B keycodes (`[0x77, macroId]` for macros) |
| `0xB4` | `RestoreUseLayers` | W | `addr = start_layer`, payload `[0; count]` | Documented (JS) | Resets `start_layer..start_layer+count` to defaults |
| `0xB5`–`0xB7` | `Get/Set/Reset SOCD` | R/W | `256`B region, `<=56`B chunks | Read verified live (`0xFF`s) | Supported on `2.0.0.7` (erased flash when unconfigured) |
| `0xB8`–`0xBA` | `Get/Set/Reset TapDance` | R/W | `512`B region, `<=56`B chunks | Read verified live (`0xFF`s) | Supported on `2.0.0.7` |
| `0xBB`–`0xBD` | `Get/Set/Reset TGL` | R/W | `128`B region, `<=56`B chunks | Read verified live (`0xFF`s) | Supported on `2.0.0.7` |
| `0xC1` | `SetKeyUpload` | W | `addr=0, payload=[0\|1]` | Documented (JS) | Live key matrix event upload toggle |
| `0xC2` | `GetMacro` | R | `addr = mode*2048 + off`, `<=56`B | **Verified live** (modes `0, 1`) | `2048`B/mode (`64`B header + `496×4`B pool) |
| `0xC3` | `SetMacro` | W | `addr = mode*2048 + off`, `<=56`B | Documented (JS) | Writes updated pool blocks + `64`B offset header |
| `0xD1` | `GetLightCount` | R | `addr=0, len=1..8` (`1`B active) | **Verified live** (`104`) | `84` key LEDs + `20` side LEDs |
| `0xD2` | `GetKeyLightColor` | R | `addr=0..312`, `54`B chunks | **Verified live** (`312`B) | `104 × 3` RGB bytes |
| `0xD5` | `GetLightState` | R | `addr=0, len=17\|22, handle=mode` | **Verified live** (`h=0, h=1`) | `22`-byte schema on `>= 1.0.17.6` |
| `0xD6` | `SetLightState` | W | `addr=offset, len=seg.len, handle=mode` | Documented (JS) | Partial or full segment RMW |
| `0xD8` | `SetSignalColor` | W | `addr=0, handle=mode`, `[idx,R,G,B...]` | Supported (`>= 1.0.16.6`) | Verified via `0xD1`/`0xD2` + JS |
| `0xE1`–`0xE2` | `Get/SetKeyboardFunc` | R/W | `addr=0, len=4, handle=mode` | Read verified live (`02 00 00 00`) | Debounce (`stabilization`), WinLock, Alt+F4, Alt+Tab |
| `0xEE` | `SetSecretKey` | HSK | `len=0, addr=0, frame[28]=key` | **Verified live** (`0x5A`, `0x11`, `0x00`) | Volatile XOR key (`0x00` = plaintext) |
| `0xEF` | `SetIapMode` | W | `addr=0, len=0` | **FORBIDDEN** | Enters bootloader DFU mode — **NEVER CALL** |
| `0xF1` | `RestoreFactory` | W | `addr=0, len=0` | **FORBIDDEN** | Full factory flash wipe — **NEVER CALL** |
| `0xF3` | `GetSleepInfo` | R | `addr=0, len=4` | **Verified live** (`01 06 18 04`) | Byte 3 (`0x04`) must be preserved |
| `0xF5` | `SetSleepCfg` | W | `addr=0, len=4` | Documented (JS) | 4-byte RMW preserving byte 3 |
| `0xFA` | `GetAppDefineSize` | R | `addr=0, len=10` (`2`B active) | **Verified live** (`03 b0` = `944`) | Big-endian `u16` AppDefine byte length |
| `0xFB` | `GetAppDefine` | R | `addr=168, len=1` | **Verified live** (`0x00` = Knob) | Valid range `0..944` (`0x00`s if OOB) |
| `0xFC` | `SetAppDefine` | W | `addr=168, payload=[0\|1]` | Documented (JS) | `0x00 = Knob`, `0x01 = Button` |
| `0xFD` | `GetDebugEnable` | R | `addr=0, len=4` | Verified live (`00 4c 01 00`) | Firmware debug status |

### 3.2 Firmware Capability Matrix & Fail-Closed Rules

| Firmware Generation | `GetLightState` (`0xD5`/`0xD6`) | `shape` / `shapeColor` / `shapeSpeed` | Per-Key RGB (`0xD1`/`0xD2`/`0xD8`) | Reserved Palette Slots | Keymaps (`0xB1`–`0xB4`) & Macros (`0xC2`/`0xC3`) | Sleep (`0xF3`/`0xF5`) & Accessory (`0xFB`/`0xFC`) |
|---|---|---|---|---|---|---|
| `<= 1.0.14.6` | `17` bytes | Unsupported | Unsupported / unverified (fail closed) | Standard | `8 × 196`B; macros supported | Supported (`sleep[3]=0x04`) |
| `1.0.15.x – 1.0.16.6` | `17` bytes | Unsupported | Supported on `>= 1.0.16.6` (`signalCustomLightMode`) | `1.0.16.6` palette indices `5` & `13` reserved | `8 × 196`B; macros supported | Supported |
| `>= 1.0.17.6` (incl. **`2.0.0.7`**) | **`22` bytes** | **Supported** (`presetShapeLightMode`) | **Supported** (`104` LEDs = `84` key + `20` side) | Standard | **`8 × 196`B; macros, SOCD/TD/TGL supported** | **Supported** (`sleep[3]=0x04`, `AppDefine=944`B) |
| Unknown / Future / Malformed `0xA1` | Fail closed | Fail closed | Fail closed | Fail closed | Fail closed | Fail closed |

**Fail-Closed Gating Invariants:**
1. Parse `0xA1` (`GetFirmwareInfo`) and `0xA0` (`GetBase`) on connect and before every mutating domain write.
2. If firmware version cannot be parsed, `major == 0`, or a requested capability flag is `false` for the detected version (e.g. `shape*` on `<= 1.0.16.6`, or `0xD8` per-key RGB on `< 1.0.16.6`), return `Error::Firmware(...)` without issuing any HID write.
3. `0xEF` (`SetIapMode`) and `0xF1` (`RestoreFactory`) MUST NEVER be exposed, encoded, or transmitted by `nuphy-mcp`.

---

## 4. Domain Protocol Specifications

### 4.1 Device & Base (`0xA1`, `0xA0`)

- **`0xA1` (`GetFirmwareInfo`)**: `addr=0, len=8, handle=0`, `6` active reply bytes:
  - `[patch, minor, major, marker, build_lo, build_hi]`
  - If `marker == 0xAA`, `build = Some(u16::from_le_bytes([build_lo, build_hi]))`, formatted as `"{major}.{minor}.{patch}.{build}"`.
  - Live FW `2.0.0.7`: `00 00 02 aa 07 00` -> `major=2, minor=0, patch=0, marker=0xAA, build=7`.
- **`0xA0` (`GetBase`)**: `addr=0, len=8, handle=0`, `6` active reply bytes:
  - `[mode, layer_count, layers_per_mode, rows, cols, extra_byte]`
  - `mode`: `0 = Mac`, `1 = Windows` (maps directly to profile `handle`).
  - `extra_entries`: if `(extra_byte & 0x80) != 0`, `extra_byte & 0x7F`, else `2`.
  - Live FW `2.0.0.7`: `00 08 04 06 10 82` -> `Mac (0)`, `8` layers (`4` per mode), `6 × 16` matrix (`96` cells), `2` extra entries (`0x82 & 0x7F = 2`).
  - Total entries per layer = `rows * cols + extra_entries = 6 * 16 + 2 = 98` entries (`98 * 2 = 196` bytes/layer; `8 * 196 = 1568` bytes total).

### 4.2 Keymaps & Knob (`0xB1`–`0xB4`)

- **Memory layout**:
  - `8` layers total (`1568` bytes), addressed linearly by byte offset `addr = layer * 196 + offset`, where `layer = mode * 4 + local_layer` (`mode 0 = Mac` layers `0..=3`; `mode 1 = Windows` layers `4..=7`; `local_layer` `0=base, 1=fn, 2=fn2, 3=fn3`).
  - Each layer holds `98` **big-endian `u16`** keycodes (`bytes[2*idx .. 2*idx+2]`).
- **Key indices (`0..=97`)**:
  - Indices `0..=95`: `6 × 16` matrix (`row * 16 + col`); unused matrix gaps hold `0x0000` (e.g. live Layer 0 `idx=15` is `0x0000`).
  - Index `60`: physical top-right press slot (`KNOB_PRESS`, factory `0x00A8` `KC_MUTE`).
  - Index `96` (`extra 0`): `KNOB_CCW` (default `0x00AA` `KC_VOL_DOWN`).
  - Index `97` (`extra 1`): `KNOB_CW` (default `0x00A9` `KC_VOL_UP`).
- **Macro keymap binding (`setMacroKey`)**:
  - On Air75 V3 (`macroLoop.supported = false`), binding a macro writes a **2-byte** entry `[0x77, macro_id]` (`0x7700 | u16::from(macro_id)`) via `0xB3` at `addr = layer * 196 + 2 * key_idx`.
  - `macro_id` MUST be in `0..=31`. Even though JS UI helpers accept a `loopCount` (`0..=255`, default `1`), `loopCount` is **not** stored in keymap flash on Air75 V3.
- **Layer reset (`0xB4` `RestoreUseLayers`)**:
  - `addr = start_layer` (0..=7), payload = `[0x00; count]` (1 byte per layer to reset). Must require explicit confirmation + backup before execution.

### 4.3 Lighting (`0xD5`/`0xD6`) & Per-Key RGB (`0xD1`/`0xD2`/`0xD8`)

#### `0xD5` (`GetLightState`) & `0xD6` (`SetLightState`)
- `handle = mode` (`0 = Mac`, `1 = Windows`). `0xD5` reads `addr = 0`, `len = 17` (`<= 1.0.16.6`) or `len = 22` (`>= 1.0.17.6`). `0xD6` writes `len` bytes starting at `addr = segment_offset` with `handle = mode`.
- **17-byte & 22-byte Field Map**:

| Byte(s) | Channel | Field | Range / Encoding |
|---|---|---|---|
| `0` | Main | `effect` | Effect ID |
| `1` | Main | `brightness` | `0..=100` |
| `2` | Main | `speed` (raw) | `0..=4` (**inverted** in UI: `ui = \|raw - 4\|`, `raw = \|ui - 4\|`) |
| `3` | Main | `direction` | Direction flag/index |
| `4` | Main | `is_rgb` / `mode_flag` | `0 \| 1` |
| `5` | Main | `color_index` / `palette` | Palette slot (`0..=7`) |
| `6..9` | Main | `rgb` | `[R, G, B]` |
| `9` | Side | `effect` | Side effect ID |
| `10` | Side | `brightness` | `0..=100` |
| `11` | Side | `speed` (raw) | `0..=4` (**inverted**: `ui = \|raw - 4\|`) |
| `12` | Side | `mode_flag` | `0 \| 1` |
| `13` | Side | `color_index` / `palette` | Palette slot |
| `14..17` | Side | `rgb` | `[R, G, B]` |
| `17` | Shape (`22`B only) | `shape` | `byte[17] & 0x07` (`0..=7`) |
| `18..21` | Shape (`22`B only) | `shape_color` | `[R, G, B]` |
| `21` | Shape (`22`B only) | `shape_speed` (raw) | `0..=4` (**inverted**: `shapeSpeed = \|byte[21] - 4\|`) |

- **Speed inversion note**: `drive.nuphy.io` stores `raw = Math.abs(uiSpeed - 4)` clamped to `0..=4` (so wire `0` = fastest UI `4`, wire `4` = slowest UI `0`). Codecs must document and expose this consistently without silently corrupting untouched bytes.
- **Verified FW `2.0.0.7` `0xD6` Write Semantics**:
  - **Effect-switch commit latency**: Changing `main.effect` (`byte[0]`, e.g. `17 <-> 21`) ACKs `0xD6` immediately and takes ~20–50 ms before `0xD5` (`GetLightState`) reflects the new `byte[0]`. Hosts should poll `0xD5` briefly on read-back mismatch.
  - **Brightness-coupled `main.rgb` scaling**: Changing `main.brightness` (`byte[1]`) to a non-zero value without rewriting `bytes[6..9]` causes FW `2.0.0.7` to rescale `bytes[6..9]` in `0xD5` proportionally (`40 00 35` at `25%` -> `59 00 4a` at `35%` -> `ff 00 d5` at `100%`). Writing `bytes[6..9]` explicitly (e.g. during `restore_backup`) restores exact RGB + brightness.

#### Per-Key RGB (`0xD1`, `0xD2`, `0xD8`) — Supported on FW `2.0.0.7` (`>= 1.0.16.6`)
- **`0xD1` (`GetLightCount`)**: `addr=0, len=1..8`, `1` active byte -> **`104`** (`0x68`) on Air75 V3 (`84` key LEDs `0..=83` + `20` side LEDs `84..=103`).
- **`0xD2` (`GetKeyLightColor`)**: Reads `104 × 3 = 312` bytes of `[R, G, B]` starting at `addr=0` in `54`-byte chunks (`6` chunks: `54, 54, 54, 54, 54, 42`).
  - **Verified FW `2.0.0.7` monitor behavior**: `0xD2` returns the **live rendered PWM LED output**, not raw unscaled flash:
    - Key LEDs `0..=83` reflect `0xD8` custom colors only when `main.effect == 21` (`SIGNAL_CUSTOM_MODE`) and `main.brightness > 0`, scaled by `main.brightness` and PWM current cap (`~200/255`, e.g. `#00ff44` -> `#00c835` at `100%`, `#00320d` at `25%`; `#000000` stays `#000000`). When `main.effect != 21` (e.g. `17` `GAMING_MODE`), `0xD2` displays the active effect's rendered colors.
    - Side LEDs `84..=103` (`bytes[252..312]`) continuously stream live `side.effect` animation frames whenever `side.effect != 2` (`STATIC_MODE`).
- **`0xD8` (`SetSignalColor`)**: Writes `[led_idx, R, G, B, ...]` (`4` bytes per LED, up to `14` LEDs = `56` bytes per frame) at `addr=0, handle=mode` (`0=Mac, 1=Win`) into the `Custom` (`21`) buffer.
- **Air75 V3 `lightMapping` rule**: `createLightMapping` uses `skipPos = 14, skipSize = 3` across the `6 × 16` matrix and explicitly aliases key indices `15` and `16` to LED index **`83`**.

### 4.4 Sleep, Accessory & Keyboard Functions (`0xF3`/`0xF5`, `0xFA`/`0xFB`/`0xFC`, `0xE1`/`0xE2`)

- **Sleep (`0xF3` `GetSleepInfo` / `0xF5` `SetSleepCfg`)**:
  - `addr = 0, len = 4, handle = 0`.
  - Payload: `[auto_sleep_enabled (0|1), level1_minutes (5..=127), level2_minutes (5..=127), reserved]`.
  - Live FW `2.0.0.7`: `01 06 18 04` (`enabled=true, level1=6m, level2=24m, reserved=0x04`).
  - **Invariant**: `0xF5` MUST read-modify-write all 4 bytes, preserving `byte[3]` (`0x04`).
- **AppDefine Size (`0xFA` `GetAppDefineSize`)**:
  - `addr = 0, len = 10` (`2` active bytes): big-endian `u16` byte length of the AppDefine table. Live FW `2.0.0.7`: `03 b0` = **`944`** bytes.
- **Accessory Mode (`0xFB` `GetAppDefine` / `0xFC` `SetAppDefine` at `addr = 168`)**:
  - `addr = 168`, `len = 1`, `handle = 0`.
  - Values: `0x00 = Knob`, `0x01 = Button`.
  - Bounds: `addr` MUST be `< app_define_size` (`944`); out-of-bounds reads return `0x00`s.
- **Keyboard Functions (`0xE1` `GetKeyboardFunc` / `0xE2` `SetKeyboardFunc`)**:
  - `addr = 0, len = 4, handle = mode` (`0=Mac, 1=Win`).
  - Live FW `2.0.0.7`: `02 00 00 00` (`[stabilization_idx, disable_windows, disable_alt_f4, disable_alt_tab]`; `stabilization_idx = 2` corresponds to `3 ms` debounce).

### 4.5 Macros (`0xC2`/`0xC3`)

- **Region Geometry**:
  - **`2048` bytes per OS mode**: `mode 0` (Mac) at `addr = 0..2048`; `mode 1` (Windows) at `addr = 2048..4096` (`addr = 2048 * mode + offset`).
  - Read/written in `<= 56`-byte chunks via `0xC2` (`GetMacro`) and `0xC3` (`SetMacro`).
- **Binary Layout (`2048` bytes)**:
  - **Offset Header (`bytes[0..64]`)**: `32 × u16_le` byte offsets (`macro_id = 0..=31`), each pointing into `[64..2048]` (or `<= 63` when empty).
  - **Action Pool (`bytes[64..2048]`)**: `1984` bytes = **`496` action slots × `4` bytes** each (`pool_offset = 64 + action_idx * 4`).
- **4-Byte Action Record (`[delay_lo, delay_hi, flags, keycode_u8]`)**:

| Byte | Field | Encoding |
|---|---|---|
| `0..2` | `delay_ms` | `u16` little-endian (`[delay_lo, delay_hi]`) |
| `2` | `flags` | Bit `6` (`0x40`): **`1` = `PressDown` (`key_down`), `0` = `LiftUp` (`key_up`)**.<br>Bit `7` (`0x80`): **`1` = `isEnd`** (final action of this macro), `0` = more actions follow.<br>Bits `0..5`: `0`. |
| `3` | `keycode_u8` | Single-byte HID keycode (`0x00..=0xFF`); **16-bit extended keycodes (`code & 0xFF00 != 0`) MUST be rejected**. |

- **Empty Slot Representation & Sentinel Rules** (verified on live FW `2.0.0.7`):
  - Live Mode `0` header contains `32 × 0x0040` (`64`), pointing to `pool[64..68] = [0x00, 0x00, 0x80, 0x00]` (`isEnd = true` sentinel written by `drive.nuphy.io`).
  - Live Mode `1` header contains `32 × 0x0000` (`0`).
  - Both modes can contain stale non-zero bytes in `pool` after an `isEnd` sentinel.
  - **Parser rules**:
    1. Treat slot `macro_id` as **empty** if `ptr <= 63`, `ptr >= 2048`, `ptr` is not 4-byte aligned, the first 4B action is `[0, 0, 0x80, 0]` / `[0, 0, 0, 0]`, or the first action has `isEnd == true` with `keycode == 0`.
    2. Stop reading a macro immediately after the action with `flags & 0x80 != 0` (`isEnd`).
- **Minimum 2-Action Rule & Validation**:
  - `drive.nuphy.io`'s `getModeMacroInfo` discards a macro (`actions = []`) if `actions.length === 0 && action[0].isEnd === true`.
  - Therefore, every non-empty encoded macro MUST contain **at least `2` actions** (for example, `key_down` + `key_up` for a single tap), with `isEnd` (`0x80`) set on the final action only.
  - Reject `macro_id > 31`, total pool actions `> 496`, or any keycode with `code & 0xFF00 != 0`.

---

## 5. Verified FW `2.0.0.7` Hex Traces

All traces below are verbatim 64-byte captures from the live USB-connected Air75 V3 running FW `2.0.0.7` (each frame is 64 bytes with `raw[3] = wrapping_sum(raw[4..64])`).

### 5.1 Pre-`0xEE` Captures (`req_key = 0x00`, FW active `secret_key = 0x11`)

These captures demonstrate the hardware's exact `rep[4..8]` echo and `rep[8..8+actual_len]` XOR behavior before `0xEE` synchronization:

#### `0xA1` (`GetFirmwareInfo`, `len=8, addr=0, handle=0`)
```text
REQ: 55 a1 00 08 08 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa a1 00 1f 08 00 00 00 11 11 13 bb 16 11 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..14] ^ 0x11` = `00 00 02 aa 07 00` (`2.0.0.7`); `rep[14..16]` are `00 00` (un-XORed).

#### `0xA0` (`GetBase`, `len=8, addr=0, handle=0`)
```text
REQ: 55 a0 00 08 08 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa a0 00 f2 08 00 00 00 11 19 15 17 01 93 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..14] ^ 0x11` = `00 08 04 06 10 82`.

#### `0xF3` (`GetSleepInfo`, `len=4, addr=0, handle=0`)
```text
REQ: 55 f3 00 04 04 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa f3 00 49 04 00 00 00 10 17 09 15 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..12] ^ 0x11` = `01 06 18 04`.

#### `0xFB@168` (`GetAppDefine`, `len=1, addr=168`, out-of-bounds anomaly)
```text
REQ: 55 fb 00 a9 01 a8 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa fb 00 a9 01 a8 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- Firmware decoded `addr = 0x00a8 ^ 0x1111 = 0x11b9` (`4537 >= 944`), leaving `rep[8..64] = 0x00`.

#### `0xD5` (`GetLightState`, `len=22, addr=0, handle=0`, mismatched key -> Windows profile)
```text
REQ: 55 d5 00 16 16 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa d5 00 26 16 00 00 00 17 23 13 11 10 11 11 14 91 15 2d 13 10 11 ee 11 11 11 11 11 11 11 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- Firmware decoded `handle = 0x00 ^ 0x11 = 0x11 != 0`, returning Windows (`handle = 1`) lighting `06 32 02 00 01 00 00 05 80 04 3c 02 01 00 ff 00 00 00 00 00 00 00` XORed with `0x11`.

---

### 5.2 `0xEE` (`SetSecretKey`) & Header Echo Verification

> **Note on unused read-request padding bytes (`REQ[8..64]`) in §5.2–§5.3:** The reference capture script left unused read-request padding bytes `8..64` as plaintext `0x00`, whereas host encoders following §2.1 and `drive.nuphy.io` XOR all of `req[4..64]` with `session_key` (producing `req[8..64] = session_key`). FW `2.0.0.7` accepts both because read commands ignore `req[8..64]` and `req[3]` checksum is computed over the transmitted wire bytes `req[4..64]`.

#### `0xEE` with `key = 0x5A` (`frame[28] = 0x5A`)
```text
REQ: 55 ee 00 61 00 00 00 00 01 04 07 0a 0d 10 13 16 19 1c 1f 22 25 28 2b 2e 31 34 37 3a 5a 40 43 46 49 4c 4f 52 55 58 5b 5e 61 64 67 6a 6d 70 73 76 79 7c 7f 82 85 88 8b 8e 91 94 97 9a 9d a0 a3 a6
REP: aa ee 00 85 5a 5a 5a 5a 5b 5e 5d 50 57 4a 49 4c 43 46 45 78 7f 72 71 74 6b 6e 6d 60 00 1a 19 1c 13 16 15 08 0f 02 01 04 3b 3e 3d 30 37 2a 29 2c 23 26 25 d8 df d2 d1 d4 cb ce cd c0 c7 fa f9 fc
```
- `rep[4..8] == [0x5A; 4]` and `rep[8..64] == req[8..64] ^ 0x5A` (`rep[28] == 0x00`).

#### `0xEE` with `key = 0x00` (`frame[28] = 0x00`, plaintext mode)
```text
REQ: 55 ee 00 4e 00 00 00 00 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 00 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22
REP: aa ee 00 4e 00 00 00 00 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 00 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22 22
```

#### Header Echo Test (`0xA1` with `req_key = 0x5A` while FW active key = `0x00`)
```text
REQ: 55 a1 00 60 52 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa a1 00 13 52 5a 5a 5a 00 00 02 aa 07 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- Confirms `rep[4..8]` echoes `req[4..8]` (`52 5a 5a 5a`) verbatim while `rep[8..14]` uses FW's active `0x00` key.

---

### 5.3 Authenticated Reads (`session_key = 0x5A` after `0xEE(0x5A)`)

#### `0xA1` (`GetFirmwareInfo`, `len=8, addr=0, handle=0`)
```text
REQ: 55 a1 00 60 52 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa a1 00 13 52 5a 5a 5a 5a 5a 58 f0 5d 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..14] ^ 0x5A` = `00 00 02 aa 07 00` -> FW **`2.0.0.7`**.

#### `0xA0` (`GetBase`, `len=8, addr=0, handle=0`)
```text
REQ: 55 a0 00 60 52 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa a0 00 e8 52 5a 5a 5a 5a 52 5e 5c 4a d8 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..14] ^ 0x5A` = `00 08 04 06 10 82` -> `Mac`, `8` layers (`4`/mode), `6×16`, `2` extras.

#### `0xF3` (`GetSleepInfo`, `len=4, addr=0, handle=0`)
```text
REQ: 55 f3 00 6c 5e 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa f3 00 c3 5e 5a 5a 5a 5b 5c 42 5e 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..12] ^ 0x5A` = `01 06 18 04` -> `auto_sleep=true`, `level1=6m`, `level2=24m`, `reserved=0x04`.

#### `0xFB@168` (`GetAppDefine`, `len=1, addr=168, handle=0`)
```text
REQ: 55 fb 00 01 5b f2 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa fb 00 5b 5b f2 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8] ^ 0x5A` = `00` -> `Knob`.

#### `0xD5` (`GetLightState`, `len=22, addr=0, handle=0` [Mac])
```text
REQ: 55 d5 00 5a 4c 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa d5 00 0d 4c 5a 5a 5a 4b 43 59 5a 5a 5a 1a 5a 6f 5a 72 58 5a 5a 35 5a 69 5a a5 5a 5a 58 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..30] ^ 0x5A` = `11 19 03 00 00 00 40 00 35 00 28 02 00 00 6f 00 33 00 ff 00 00 02` (`22`B: main `#400035`, side `#6f0033`, `shape=0`, `shapeColor=#ff0000`, `shapeSpeed_raw=2`).

#### `0xD5` (`GetLightState`, `len=22, addr=0, handle=1` [Windows])
```text
REQ: 55 d5 00 5b 4c 5a 5a 5b 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa d5 00 05 4c 5a 5a 5b 5c 68 58 5a 5b 5a 5a 5f da 5e 66 58 5b 5a a5 5a 5a 5a 5a 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8..30] ^ 0x5A` = `06 32 02 00 01 00 00 05 80 04 3c 02 01 00 ff 00 00 00 00 00 00 00`.

#### `0xD1` (`GetLightCount`, `len=8, addr=0, handle=0`)
```text
REQ: 55 d1 00 60 52 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa d1 00 92 52 5a 5a 5a 32 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
```
- `rep[8] ^ 0x5A` = `0x68` = **`104`** LEDs (`84` key + `20` side).

#### `0xD2` (`GetKeyLightColor`, chunk 0: `len=54, addr=0, handle=0`)
```text
REQ: 55 d2 00 7a 6c 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa d2 00 a6 6c 5a 5a 5a 68 5a 7c 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 5a 00 00
```
- `rep[8..62] ^ 0x5A` = `32 00 26 00 ... 00` (`LED 0 = #320026`, `LEDs 1..17 = #000000`); bytes `62..64` are `00 00`.

#### `0xB1` (`GetDefaultKeys`, chunk 0: `len=56, addr=0, handle=0`)
```text
REQ: 55 b1 00 70 62 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa b1 00 20 62 5a 5a 5a 5a 73 5a 33 5a 30 24 5c 24 5d 24 52 24 4c 5a f6 5a f4 5a f1 5a f2 5a f0 5a f3 24 51 5a 13 5a 5a 5a 6f 5a 44 5a 45 5a 7a 5a 7b 5a 78 5a 79 5a 7e 5a 7f 5a 7c 5a 7d 5a 77
```
- `rep[8..64] ^ 0x5A` = `00 29 00 69 00 6a 7e 06 7e 07 7e 08 7e 16 00 ac 00 ae 00 ab 00 a8 00 aa 00 a9 7e 0b 00 49 00 00 00 35 00 1e 00 1f 00 20 00 21 00 22 00 23 00 24 00 25 00 26 00 27 00 2d`.

#### `0xB2` (`GetUseKeys`, chunk 0: `len=56, addr=0, handle=0`)
```text
REQ: 55 b2 00 70 62 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa b2 00 20 62 5a 5a 5a 5a 73 5a 33 5a 30 24 5c 24 5d 24 52 24 4c 5a f6 5a f4 5a f1 5a f2 5a f0 5a f3 24 51 5a 13 5a 5a 5a 6f 5a 44 5a 45 5a 7a 5a 7b 5a 78 5a 79 5a 7e 5a 7f 5a 7c 5a 7d 5a 77
```
- Matches `0xB1` on row 0 (`idx 0..27`); custom keymap remaps appear at their corresponding byte offsets in subsequent chunks.

#### `0xC2` (`GetMacro`, mode 0 chunk 0: `len=56, addr=0, handle=0`)
```text
REQ: 55 c2 00 70 62 5a 5a 5a 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00
REP: aa c2 00 20 62 5a 5a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a 1a 5a
```
- `rep[8..64] ^ 0x5A` = `28 × (40 00)` (`u16_le = 64`), pointing to `[00, 00, 80, 00]` (`isEnd = true` sentinel at `pool[64..68]`).

#### Additional Verified Read-Only Payloads (`session_key = 0x5A`)
- `0xFA` (`GetAppDefineSize`, `len=10`): `REQ: 55 fa 00 5e 50 5a 5a 5a ...` -> `REP: aa fa 00 a1 50 5a 5a 5a 59 ea 00 ...` -> `59 ea ^ 5a = 03 b0` (`944` bytes).
- `0xE1` (`GetKeyboardFunc`, `len=4, handle=0 & 1`): `rep[8..12] = 58 5a 5a 5a` -> `02 00 00 00`.
- `0xB5`/`0xB8`/`0xBB` (`GetSOCD`/`GetTapDance`/`GetTGL`, `len=16`): `rep[8..24] = 16 × 0xa5` -> `16 × 0xff`.
- `0x2F` (`GetDongelName`, `len=20`): `rep[8..28] = 20 × 0x5a` -> `20 × 0x00`.
- `0xFD` (`GetDebugEnable`, `len=4`): `rep[8..12] = 5a 16 5b 5a` -> `00 4c 01 00`.
