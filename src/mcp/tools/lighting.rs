use std::collections::BTreeMap;
use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ErrorData};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::domain::{
    self, LightingPatch, MainLightingPatch, PerKeyColorSpec, ShapeLightingPatch, SideLightingPatch,
};
use crate::error::Error;
use crate::mcp::dto::{LightingDto, MutationResultDto, parse_optional_os_mode};
use crate::mcp::run_tool_blocking;
use crate::mcp::server::NuphyMcpServer;
use crate::protocol::lighting::parse_hex_rgb;

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct GetLightingArgs {
    /// Optional OS profile mode ("mac" or "windows"); defaults to active keyboard mode.
    os_mode: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct MainLightingPatchDto {
    /// Main backlight effect name or numeric ID (`1..=22`, e.g. `"Static"`, `"Wave"`, `"Custom"`, `"Shape"`).
    effect: Option<String>,
    /// Numeric main backlight effect ID (`1..=22`; fails if combined with a conflicting `effect`).
    effect_id: Option<u8>,
    /// Main backlight brightness percentage (`0..=100`).
    brightness: Option<u8>,
    /// Main backlight UI speed (`0..=4`, where `4` is fastest and `0` is slowest; stored inverted as `4 - speed`).
    speed: Option<u8>,
    /// Raw S4 wire speed (`0..=4`, where `0` is fastest and `4` is slowest; fails if combined with a conflicting `speed`).
    raw_speed: Option<u8>,
    /// Animation direction (`0` = down/right, `1` = up/left) for directional effects.
    direction: Option<u8>,
    /// Raw color mode flag (`0` = custom RGB, `1` = rainbow; locked to `0` for noRGB effects `17..=19`).
    mode_flag: Option<u8>,
    /// Rainbow mode toggle (`false` = custom RGB, `true` = rainbow; fails if combined with a conflicting `mode_flag`).
    is_rgb: Option<bool>,
    /// Palette slot index (`0..=7`).
    palette: Option<u8>,
    /// Main backlight color as `#RRGGBB` hex string.
    color: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct SideLightingPatchDto {
    /// Side LED effect name or numeric ID (`0..=4`, e.g. `"Time"`, `"Neon"`, `"Static"`, `"Breathe"`, `"Rhythm"`).
    effect: Option<String>,
    /// Numeric side LED effect ID (`0..=4`; fails if combined with a conflicting `effect`).
    effect_id: Option<u8>,
    /// Side LED brightness percentage (`0..=100`).
    brightness: Option<u8>,
    /// Side LED UI speed (`0..=4`, where `4` is fastest and `0` is slowest; stored inverted as `4 - speed`).
    speed: Option<u8>,
    /// Raw S4 wire speed (`0..=4`, where `0` is fastest and `4` is slowest; fails if combined with a conflicting `speed`).
    raw_speed: Option<u8>,
    /// Raw color mode flag (`0` = custom RGB, `1` = rainbow).
    mode_flag: Option<u8>,
    /// Rainbow mode toggle (`false` = custom RGB, `true` = rainbow; fails if combined with a conflicting `mode_flag`).
    is_rgb: Option<bool>,
    /// Side LED palette slot index (`0..=7`).
    palette: Option<u8>,
    /// Side LED color as `#RRGGBB` hex string.
    color: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct ShapeLightingPatchDto {
    /// Preset decorative shape name or numeric ID (`0..=7`, e.g. `"Heart"`, `"Smiley"`, `"Butterfly"`).
    shape: Option<String>,
    /// Numeric preset decorative shape ID (`0..=7`, 22-byte firmware only; fails if combined with a conflicting `shape`).
    shape_id: Option<u8>,
    /// Decorative shape color as `#RRGGBB` hex string.
    color: Option<String>,
    /// Decorative shape UI speed (`0..=4`, where `4` is fastest and `0` is slowest).
    speed: Option<u8>,
    /// Raw S4 wire speed (`0..=4`, where `0` is fastest and `4` is slowest; fails if combined with a conflicting `speed`).
    raw_speed: Option<u8>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct SetLightingArgs {
    /// Partial update for the main backlight channel (`bytes 0..9`).
    main: Option<MainLightingPatchDto>,
    /// Partial update for the side LED channel (`bytes 9..17`).
    side: Option<SideLightingPatchDto>,
    /// Partial update for the 22-byte decorative preset shape channel (`bytes 17..22`; alias of `decorative`).
    shape: Option<ShapeLightingPatchDto>,
    /// Partial update for the 22-byte decorative preset shape channel (`bytes 17..22`; cannot be combined with `shape`).
    decorative: Option<ShapeLightingPatchDto>,
    /// Preview diff without writing to hardware or creating a backup.
    dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct SetPerKeyRgbArgs {
    /// Map of key name (or `SIDE_0..SIDE_19`) to #RRGGBB hex color.
    keys: BTreeMap<String, String>,
    /// Optional #RRGGBB fill color applied to all non-specified LEDs before painting `keys`.
    clear_others: Option<String>,
    /// Preview diff without writing to hardware or creating a backup.
    dry_run: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
struct RestoreLightingArgs {
    /// Optional backup ID; defaults to the latest lighting/per-key backup for current FW and OS mode.
    backup_id: Option<String>,
    /// Preview restore diff without writing to hardware.
    dry_run: Option<bool>,
}

#[tool_router(router = lighting_tool_router, vis = "pub(super)")]
impl NuphyMcpServer {
    /// Read active main, side, decorative shape, and per-key RGB lighting state.
    #[tool(
        name = "get_lighting",
        description = "Read current main, side, 22-byte decorative shape, and per-key RGB lighting state."
    )]
    async fn get_lighting(
        &self,
        Parameters(args): Parameters<GetLightingArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        run_tool_blocking(move || {
            let mode = parse_optional_os_mode(args.os_mode.as_deref())?;
            let view = domain::get_lighting(&session, mode)?;
            Ok(LightingDto::from(&view))
        })
        .await
    }

    /// Update main, side, and/or decorative shape lighting while preserving untouched channels/bytes.
    #[tool(
        name = "set_lighting",
        description = "Update main, side, and/or decorative lighting channels with RMW, atomic backup, and read-back verification."
    )]
    async fn set_lighting(
        &self,
        Parameters(args): Parameters<SetLightingArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            if args.shape.is_some() && args.decorative.is_some() {
                return Err(Error::Validation(
                    "specify either 'shape' or 'decorative', not both".to_owned(),
                ));
            }
            let patch = LightingPatch {
                main: args.main.map(|m| MainLightingPatch {
                    effect: m.effect,
                    effect_id: m.effect_id,
                    brightness: m.brightness,
                    speed: m.speed,
                    raw_speed: m.raw_speed,
                    direction: m.direction,
                    mode_flag: m.mode_flag,
                    is_rgb: m.is_rgb,
                    palette: m.palette,
                    color: m.color,
                }),
                side: args.side.map(|s| SideLightingPatch {
                    effect: s.effect,
                    effect_id: s.effect_id,
                    brightness: s.brightness,
                    speed: s.speed,
                    raw_speed: s.raw_speed,
                    mode_flag: s.mode_flag,
                    is_rgb: s.is_rgb,
                    palette: s.palette,
                    color: s.color,
                }),
                shape: args.shape.or(args.decorative).map(|sh| ShapeLightingPatch {
                    shape: sh.shape,
                    shape_id: sh.shape_id,
                    color: sh.color,
                    speed: sh.speed,
                    raw_speed: sh.raw_speed,
                }),
            };
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::set_lighting(&session, &store, &patch, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }

    /// Paint individual per-key or side LEDs (capability-gated by firmware).
    #[tool(
        name = "set_per_key_rgb",
        description = "Paint per-key RGB LEDs by key name -> #RRGGBB map (capability-gated; atomic backup and read-back verified)."
    )]
    async fn set_per_key_rgb(
        &self,
        Parameters(args): Parameters<SetPerKeyRgbArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            if args.keys.is_empty() && args.clear_others.is_none() {
                return Err(Error::Validation(
                    "at least one key entry in 'keys' or 'clear_others' is required".to_owned(),
                ));
            }
            let specs: Vec<PerKeyColorSpec> = args
                .keys
                .into_iter()
                .map(|(k, c)| PerKeyColorSpec::key(k, c))
                .collect();
            let clear_rgb = args
                .clear_others
                .as_deref()
                .map(parse_hex_rgb)
                .transpose()?;
            let dry_run = args.dry_run.unwrap_or(false);
            let res = domain::set_per_key_rgb(&session, &store, &specs, clear_rgb, dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }

    /// Restore lighting or per-key RGB from an explicit or latest matching backup.
    #[tool(
        name = "restore_lighting",
        description = "Restore lighting or per-key RGB from a specified backup_id or the latest matching lighting backup."
    )]
    async fn restore_lighting(
        &self,
        Parameters(args): Parameters<RestoreLightingArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let session = Arc::clone(&self.session);
        let store = Arc::clone(&self.store);
        run_tool_blocking(move || {
            let dry_run = args.dry_run.unwrap_or(false);
            let res =
                domain::restore_lighting(&session, &store, args.backup_id.as_deref(), dry_run)?;
            Ok(MutationResultDto::from(&res))
        })
        .await
    }
}
