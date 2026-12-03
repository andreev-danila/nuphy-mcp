# `nuphy-mcp`

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.92%2B-orange.svg)](rust-toolchain.toml)
[![MCP](https://img.shields.io/badge/MCP-stdio%202025--03--26-green.svg)](https://modelcontextprotocol.io)

A standalone, safe-Rust [Model Context Protocol (MCP)](https://modelcontextprotocol.io) `stdio` server for configuring the **NuPhy Air75 V3** mechanical keyboard directly over USB HID.

Configure keymaps, Mac/Windows layers, rotary knob bindings, RGB lighting, per-key RGB, sleep timers, knob/button accessory mode, and onboard macros through any MCP-compatible AI agent or chat client—with no dependency on `drive.nuphy.io`, browser WebHID prompts, or external CLI tools.

<p align="center">
  <a href="assets/demo.mp4">
    <img src="assets/demo.gif" alt="nuphy-mcp demo: AI agent changing NuPhy Air75 V3 RGB backlight over USB HID" width="100%" />
  </a>
</p>
<p align="center">
  <sub><a href="assets/demo.mp4">Watch full 1080p 60fps MP4 with audio</a></sub>
</p>

---

## Features

- **Device & Firmware Introspection**: Read firmware version, active OS profile (`mac` / `windows`), `6×16` matrix geometry, extra knob slots, and fail-closed hardware capability flags.
- **Keymaps, Layers & Knob Bindings**: Inspect diffs against factory defaults, batch-remap keys across all 8 layers (`mac.base..fn3`, `windows.base..fn3`) and rotary knob slots (`KNOB_CW`, `KNOB_CCW`, `KNOB_PRESS`), bind `MO(n)` or `MACRO(id)`, and reset layers to factory defaults.
- **RGB Lighting & Decorative Shapes**: Read and update main backlight effects, side LEDs, and 22-byte decorative preset shapes (effect, hex color, brightness, speed, direction, palette, rainbow toggle), routed cleanly to the active OS profile handle.
- **Per-Key RGB Painting**: Paint individual keys by physical key name (`{"ESC": "#ff0000", "WASD": ...}`) using `0xD8`, with firmware capability gating and PWM brightness-aware read-back verification.
- **Sleep & Accessory Settings**: Configure auto-sleep toggle, Level 1 and Level 2 sleep timers (`5..=127` minutes), and top-right accessory mode (`knob` / `button`) while preserving reserved firmware bytes.
- **Onboard Macros**: List, create/update, and delete macros across 32 slots (`0..=31`, 496-action shared pool per OS mode) using structured `tap`, `key_down`, `key_up`, `delay_ms`, and `text` steps.
- **Built-In Safety & Recovery**: Every mutating tool supports `dry_run`, creates an atomic SHA-256 verified local backup before writing, reads hardware state back to verify the change, and provides one-step `restore_backup` rollback.
- **Mock Mode**: Run `nuphy-mcp serve --mock` against an in-memory Air75 V3 FW `2.0.0.7` simulator for development and automated testing without physical hardware.

---

## Hardware & Platform Support

| Requirement | Details |
| --- | --- |
| **Keyboard** | NuPhy Air75 V3 (`VID 0x19F5`, `PID 0x1028`) |
| **Connection** | **Wired USB-C** in wired mode (Bluetooth does not expose the raw HID configuration interface) |
| **Firmware** | Verified live on **`2.0.0.7`** (22-byte lighting, decorative shapes, per-key RGB, macros). Earlier `1.0.x` 17-byte lighting schemas are supported with automatic capability gating. |
| **macOS** | Tested on Apple Silicon (`arm64`). Uses `hidapi` with `macos-shared-device`—works without `sudo` and without macOS Input Monitoring prompts. |
| **Linux** | Uses `hidapi` (`hidraw`). Requires a `udev` rule for non-root access (see below). |

> **Note:** Close any open `drive.nuphy.io` browser tab while writing from `nuphy-mcp`. Both clients negotiate the keyboard's volatile `0xEE` XOR session key; if another client rotates the key mid-session, `nuphy-mcp` detects the mismatch and renegotiates once automatically.

### Linux `udev` Permissions

To run without `sudo` on Linux, install `/etc/udev/rules.d/70-nuphy-air75v3.rules`:

```udev
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="19f5", ATTRS{idProduct}=="1028", MODE="0660", TAG+="uaccess"
```

Then reload rules and replug the keyboard:

```bash
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw --property-match=ID_VENDOR_ID=19f5 --action=change
```

---

## Installation

### Prerequisites

- Rust toolchain `1.92+` (`cargo`, `rustfmt`, `clippy`)
- On Linux: C compiler, `pkg-config`, and `libudev` development headers

### Build & Install from Source

```bash
git clone https://github.com/andreev-danila/nuphy-mcp.git
cd nuphy-mcp
cargo install --locked --path .
```

This installs the optimized binary to `~/.cargo/bin/nuphy-mcp`.

---

## Quick Start

### 1. Run a Read-Only Hardware Probe

Plug in your NuPhy Air75 V3 over USB-C (switched to wired mode) and run:

```bash
nuphy-mcp probe
# or structured JSON output:
nuphy-mcp probe --json
```

`probe` is strictly read-only (aside from negotiating the volatile `0xEE` RAM session key) and reports discovered HID interfaces, firmware version, enabled capabilities, OS mode, matrix geometry, sleep timers, accessory mode, and current lighting state.

### 2. Run the MCP Server

```bash
# Live USB HID mode
nuphy-mcp serve

# In-memory simulator (no keyboard required)
nuphy-mcp serve --mock

# Custom backup directory (overrides NUPHY_MCP_BACKUP_DIR and platform default)
nuphy-mcp serve --backup-dir /path/to/backups
```

By default, atomic backups are stored in:
- **macOS**: `~/Library/Application Support/nuphy-mcp/backups`
- **Linux**: `$XDG_STATE_HOME/nuphy-mcp/backups` (fallback `~/.local/state/nuphy-mcp/backups`)

You can also override this path via the `NUPHY_MCP_BACKUP_DIR` environment variable.

---

## MCP Client Configuration

Use the absolute path to your installed `nuphy-mcp` binary (GUI apps may not include `~/.cargo/bin` in `PATH`).

### Antigravity (`~/.gemini/config/mcp_config.json`)

```json
{
  "mcpServers": {
    "nuphy": {
      "command": "/path/to/.cargo/bin/nuphy-mcp",
      "args": ["serve"],
      "disabled": false
    }
  }
}
```

### Claude Desktop / Generic `stdio` MCP Client

```json
{
  "mcpServers": {
    "nuphy": {
      "command": "/path/to/.cargo/bin/nuphy-mcp",
      "args": ["serve"]
    }
  }
}
```

### Example Prompts

Once connected, talk to your keyboard directly in chat:

- *"Show me my Air75 V3 firmware version, current lighting, and modified keys."*
- *"Set my side lights to soft cyan (`#5ce1e6`) at 30% brightness."*
- *"Preview remapping `CAPS` to `ESC` on `mac.base` with `dry_run` first, then apply it."*
- *"Bind `KNOB_PRESS` to `MUTE` on Mac base layer."*
- *"Paint `ESC` red and `W`, `A`, `S`, `D` green on the custom per-key RGB layer."*
- *"Set sleep timers to 10 minutes (Level 1) and 30 minutes (Level 2)."*
- *"Create a macro in slot 0 that taps `Cmd+Shift+4` and bind it to the yellow key on `mac.fn`."*
- *"List my recent backups and restore the previous lighting backup."*

---

## MCP Surface Reference

### Tools (15)

| Category | Tool | Description |
| --- | --- | --- |
| **Device** | `get_device_state` | Full read-only snapshot: firmware, capabilities, settings, lighting, modified key count, and active macro count. |
| **Keymap & Knob** | `get_keymap` | Read active layers, rotary knob bindings, and diffs versus factory defaults (`layer`, `changed_only`). |
| **Keymap & Knob** | `update_keymap` | Batch remap keys and knob bindings by human key names (`dry_run`, atomic backup, read-back verified). |
| **Keymap & Knob** | `reset_keymap_layer` | Reset a layer, OS mode (`mac`/`windows`), or `all` keymaps to factory defaults (requires `confirm: true` unless `dry_run: true`). |
| **Lighting** | `get_lighting` | Read main backlight, side LEDs, 22-byte decorative shape, and per-key RGB state. |
| **Lighting** | `set_lighting` | Partially update main, side, and/or decorative channels with RMW, backup, and read-back verification (`dry_run` supported). |
| **Lighting** | `set_per_key_rgb` | Paint per-key RGB LEDs via a `key -> #RRGGBB` map (capability-gated, atomic backup, read-back verified). |
| **Lighting** | `restore_lighting` | Restore lighting or per-key RGB from a specific `backup_id` or the latest matching lighting backup. |
| **Settings** | `get_settings` | Read sleep settings (`auto_sleep`, `level1_minutes`, `level2_minutes`, `reserved_byte`) and `accessory` mode. |
| **Settings** | `update_settings` | Update sleep timers (`5..=127` min) and/or accessory mode (`knob` / `button`) while preserving the reserved byte. |
| **Macros** | `list_macros` | List active onboard macro slots (`0..=31`) and remaining 496-action pool capacity. |
| **Macros** | `upsert_macro` | Create or replace a macro slot using `key_down`, `key_up`, `tap`, `delay_ms`, and `text` steps (`dry_run` supported). |
| **Macros** | `delete_macro` | Clear a macro slot, compact the action pool, and report any keymap entries still referencing it. |
| **Recovery** | `list_backups` | List all pre-mutation backups (newest first) with timestamps, categories, firmware version, and OS mode. |
| **Recovery** | `restore_backup` | Restore a backup by `backup_id` after verifying its SHA-256 digest, firmware version, and OS mode (`dry_run` supported). |

### Resources (9)

| URI | Description |
| --- | --- |
| `nuphy://device/info` | Firmware version, OS mode, matrix geometry, and fail-closed capability flags |
| `nuphy://keymap/current` | All 8 keymap layers, rotary knob bindings, and diffs versus factory defaults |
| `nuphy://lighting/current` | Active OS profile main, side, decorative shape, and per-key RGB state |
| `nuphy://settings/current` | Sleep timer configuration, preserved reserved byte, and accessory mode |
| `nuphy://macros/current` | Active OS profile macro slots and 496-action pool usage |
| `nuphy://reference/keycodes` | Supported QMK/NuPhy keycodes, aliases, `MO(n)`, and `MACRO(id)` bindings |
| `nuphy://reference/positions` | Air75 V3 `6×16` matrix key names, coordinates, and knob slots |
| `nuphy://reference/effects` | Main effects, side effects, 22-byte decorative shapes, and parameter bounds |
| `nuphy://backups/index` | Backup directory path and index of atomic pre-mutation snapshots |

---

## Safety & Reliability Design

`nuphy-mcp` is built for daily-use hardware safety:

1. **8-Step Read-Modify-Write Pipeline**: Every mutating operation refreshes device/firmware info, checks capability gates, reads current state, validates inputs and computes a diff (skipping no-ops), previews changes if `dry_run: true`, atomically saves a SHA-256 checksummed backup, writes chunked S4 frames (`<= 56` payload bytes), and reads back hardware state to confirm the mutation succeeded.
2. **Reserved-Byte & Profile Preservation**: Sleep writes preserve unknown/reserved byte 3 (`0x04` on FW `2.0.0.7`); lighting operations preserve untouched channels and route explicitly to the active OS handle (`0 = Mac`, `1 = Windows`).
3. **Single-Writer HID Lock**: All USB HID exchanges serialize through one `Mutex`-guarded `HidSession` with retry and reconnect handling so concurrent MCP calls cannot interleave 64-byte packets.
4. **No Bootloader / Factory-Wipe Commands**: Dangerous firmware flashing (`0xEF`) and full factory wipe (`0xF1`) opcodes are intentionally excluded and never encoded or sent.
5. **Compile-Time Rust Guardrails**:
   - `unsafe_code = "forbid"`
   - `clippy::all = "deny"`, `pedantic` + `nursery` warnings enabled (`-D warnings` in CI)
   - `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `todo = "deny"`, `dbg_macro = "deny"`
   - `print_stdout = "deny"` (all server logs go to `stderr` via `tracing`, preventing JSON-RPC `stdio` corruption)

---

## Architecture

```text
src/
├── lib.rs                      # Library exports
├── main.rs                     # CLI entrypoint (`probe`, `serve`)
├── error.rs                    # Unified typed errors (`thiserror`)
├── protocol/                   # Pure deterministic NuPhy IO S4 byte codecs (zero I/O)
│   ├── frame.rs                # 64-byte framing, checksum, XOR mask, 0xEE handshake, chunking
│   ├── device.rs               # 0xA0 GetBase, 0xA1 GetFirmwareInfo, capability matrix
│   ├── keymap.rs               # 0xB1-0xB4 codecs, Air75 V3 positions, QMK/NuPhy keycodes
│   ├── lighting.rs             # 0xD1/0xD2/0xD5/0xD6/0xD8 codecs (17B & 22B schemas, per-key RGB)
│   ├── settings.rs             # 0xF3/0xF5 sleep block, 0xFA/0xFB/0xFC app-define accessory
│   └── macros.rs               # 0xC2/0xC3 2048B offset-table + 496-action pool codec
├── hid/                        # USB HID transport and session serialization
│   ├── hidapi_transport.rs     # Live hidapi transport (`macos-shared-device` / Linux hidraw)
│   ├── mock.rs                 # Full in-memory Air75 V3 FW 2.0.0.7 simulator
│   └── session.rs              # Mutex single-writer, 0xEE session key management, retries
├── domain/                     # Safe business logic, diffing, backups, read-back verification
│   ├── backup.rs               # Atomic SHA-256 BackupStore with `index.lock` concurrency safety
│   ├── keymap.rs               # Keymap/knob patching, diffing, backup/restore, layer reset
│   ├── lighting.rs             # Main/side/decorative updates, per-key RGB, PWM read-back check
│   ├── settings.rs             # Sleep RMW and accessory switching
│   └── macros.rs               # Macro CRUD, pool compaction, dangling keymap reference checks
└── mcp/                        # `rmcp` stdio MCP server
    ├── server.rs               # `ServerHandler` implementation and `stdio` runner
    ├── dto.rs                  # `schemars` JSON Schema input/output types
    ├── resources.rs            # 9 `nuphy://` read-only resources
    └── tools/                  # 15 typed MCP tools
docs/
└── protocol-s4.md              # Detailed NuPhy IO S4 USB HID wire protocol specification
tests/
├── mcp_integration.rs          # In-process `rmcp` client/server integration tests
└── e2e/                        # Opaque-box stdio MCP E2E suite (125 cases: `--mock` & `--live`)
```

For full packet layouts, command opcodes, XOR rules, and verified FW `2.0.0.7` hex traces, see [docs/protocol-s4.md](docs/protocol-s4.md).

---

## Development & Testing

This repository includes [mise.toml](mise.toml), [lefthook.yml](lefthook.yml), [rustfmt.toml](rustfmt.toml), [clippy.toml](clippy.toml), and [deny.toml](deny.toml).

### Run Standard Checks

```bash
# Using mise (runs fmt-check, strict clippy, and all unit + integration tests)
mise run check

# Or directly with Cargo
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

### Enable Git Pre-Commit / Pre-Push Hooks

```bash
lefthook install
```

### Run the Opaque-Box E2E Suite

```bash
# Build binary first
cargo build

# Harness self-tests
python3 tests/e2e/run_e2e.py --self-test --verbose

# Full 125-case mock suite over stdio MCP (no hardware required)
python3 tests/e2e/run_e2e.py --tier all

# Sequential live Air75 V3 hardware suite (reversible writes with verified teardown)
python3 tests/e2e/run_e2e.py --live --tier all
```

---

## Disclaimer

This is an independent open-source project and is not affiliated with, endorsed by, or supported by NuPhy. Modifying keyboard configuration over USB HID is done at your own risk; `nuphy-mcp` creates automatic backups before writes and excludes firmware-flashing opcodes, but you should keep a backup of important layouts.

## License

Licensed under the [MIT License](LICENSE).
