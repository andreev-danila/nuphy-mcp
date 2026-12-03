use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use nuphy_mcp::domain::BackupStore;
use nuphy_mcp::error::{Error, Result as CrateResult};
use nuphy_mcp::hid::{
    HidApiTransport, HidSession, MockTransport, ProbeReport, probe_connected_air75_v3,
};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "nuphy-mcp",
    version,
    about = "NuPhy Air75 V3 MCP server and HID diagnostics"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run a strictly read-only USB HID probe against a connected NuPhy Air75 V3.
    Probe {
        /// Output full diagnostic report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the MCP stdio server for configuring a connected NuPhy Air75 V3.
    Serve {
        /// Use an in-memory `MockTransport` seeded with FW 2.0.0.7 instead of live USB HID.
        #[arg(long)]
        mock: bool,
        /// Override backup storage directory (defaults to `NUPHY_MCP_BACKUP_DIR` or platform user data dir).
        #[arg(long, value_name = "PATH")]
        backup_dir: Option<PathBuf>,
    },
}

fn format_lighting_line(light: &nuphy_mcp::protocol::LightStateSnapshot) -> String {
    let shape_suffix = match (light.shape, light.shape_color, light.shape_speed) {
        (Some(shape), Some(color), Some(speed)) => format!(
            " shape(id={} rgb=#{:02x}{:02x}{:02x} spd={})",
            shape, color[0], color[1], color[2], speed
        ),
        _ => String::new(),
    };
    format!(
        "Lighting (handle {}, {} bytes): main(effect={} br={} spd={} dir={} flag={} pal={} rgb=#{:02x}{:02x}{:02x}) side(effect={} br={} spd={} flag={} pal={} rgb=#{:02x}{:02x}{:02x}){shape_suffix} (raw: {})",
        light.profile_handle,
        light.byte_len,
        light.main_effect,
        light.main_brightness,
        light.main_speed,
        light.main_direction,
        light.main_mode_flag,
        light.main_palette,
        light.main_rgb[0],
        light.main_rgb[1],
        light.main_rgb[2],
        light.side_effect,
        light.side_brightness,
        light.side_speed,
        light.side_mode_flag,
        light.side_palette,
        light.side_rgb[0],
        light.side_rgb[1],
        light.side_rgb[2],
        light.raw_hex,
    )
}

#[allow(clippy::print_stdout)]
fn print_probe_report(report: &ProbeReport, as_json: bool) -> Result<(), String> {
    if as_json {
        let rendered = serde_json::to_string_pretty(report).map_err(|err| err.to_string())?;
        println!("{rendered}");
        return Ok(());
    }

    println!(
        "Discovered NuPhy HID interfaces: {}",
        report.interfaces.len()
    );
    for iface in &report.interfaces {
        let marker = if iface.is_control_candidate { "*" } else { " " };
        println!(
            "  [{marker}] vid=0x{:04x} pid=0x{:04x} iface={} usage_page=0x{:04x} usage=0x{:04x} product={}",
            iface.vendor_id,
            iface.product_id,
            iface.interface_number,
            iface.usage_page,
            iface.usage,
            iface.product.as_deref().unwrap_or("<unknown>"),
        );
    }
    println!("Selected control path: {}", report.selected_path);
    println!(
        "Session key negotiated (0xEE): {}",
        report.session_key_negotiated
    );

    match &report.firmware {
        Ok(fw) => println!("Firmware: {} (raw: {})", fw.version, fw.raw_hex),
        Err(err) => println!("Firmware: ERROR ({err})"),
    }
    match &report.capabilities {
        Ok(caps) => println!(
            "Capabilities: light_bytes={} decorative={} per_key_rgb={} macros={} sleep={} accessory={}",
            caps.light_state_len,
            caps.has_decorative_lighting,
            caps.supports_per_key_rgb,
            caps.supports_macros,
            caps.supports_sleep_config,
            caps.supports_accessory_mode,
        ),
        Err(err) => println!("Capabilities: ERROR ({err})"),
    }
    match &report.base {
        Ok(base) => println!(
            "Base: mode={:?} layers={} ({}/mode) matrix={}x{} extra={} (raw: {})",
            base.mode,
            base.layer_count,
            base.layers_per_mode,
            base.rows,
            base.cols,
            base.extra_entries,
            base.raw_hex,
        ),
        Err(err) => println!("Base: ERROR ({err})"),
    }
    match &report.sleep {
        Ok(sleep) => println!(
            "Sleep: enabled={} level1={}m level2={}m reserved=0x{:02x} (raw: {})",
            sleep.auto_sleep_enabled,
            sleep.level1_minutes,
            sleep.level2_minutes,
            sleep.reserved,
            sleep.raw_hex,
        ),
        Err(err) => println!("Sleep: ERROR ({err})"),
    }
    match &report.accessory {
        Ok(mode) => println!("Accessory: {mode:?}"),
        Err(err) => println!("Accessory: ERROR ({err})"),
    }
    match &report.lighting {
        Ok(light) => println!("{}", format_lighting_line(light)),
        Err(err) => println!("Lighting: ERROR ({err})"),
    }

    Ok(())
}

fn run_serve(mock: bool, backup_dir: Option<PathBuf>) -> CrateResult<()> {
    let store = match backup_dir {
        Some(dir) => BackupStore::new(dir),
        None => BackupStore::open_default()?,
    };

    let session = if mock {
        tracing::info!("starting nuphy-mcp serve with MockTransport (FW 2.0.0.7)");
        HidSession::from_transport(MockTransport::fw_2_0_0_7())
    } else {
        let (transport, _, selected_path) = HidApiTransport::open_air75_v3()?;
        tracing::info!("opened Air75 V3 control interface at {selected_path}");
        HidSession::from_transport(transport)
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| Error::Protocol(format!("failed to start tokio runtime: {err}")))?;
    runtime.block_on(nuphy_mcp::mcp::serve_stdio(
        Arc::new(session),
        Arc::new(store),
    ))
}

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Probe { json } => match probe_connected_air75_v3() {
            Ok(report) => match print_probe_report(&report, json) {
                Ok(()) => std::process::ExitCode::SUCCESS,
                Err(err) => {
                    tracing::error!("{err}");
                    std::process::ExitCode::FAILURE
                }
            },
            Err(err) => {
                tracing::error!("{err}");
                std::process::ExitCode::FAILURE
            }
        },
        Command::Serve { mock, backup_dir } => match run_serve(mock, backup_dir) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => {
                tracing::error!("{err}");
                std::process::ExitCode::FAILURE
            }
        },
    }
}
