use std::sync::Arc;

use rmcp::model::{ErrorData, ReadResourceResult, Resource, ResourceContents};
use serde::Serialize;

use crate::domain::{self, BackupStore};
use crate::hid::HidSession;
use crate::mcp::dto::{
    BackupMetadataDto, BackupsListDto, DeviceInfoDto, KeymapResourceDto, LightingDto, MacrosDto,
    SettingsDto, build_reference_effects, build_reference_keycodes, build_reference_positions,
};

const URI_DEVICE_INFO: &str = "nuphy://device/info";
const URI_KEYMAP_CURRENT: &str = "nuphy://keymap/current";
const URI_LIGHTING_CURRENT: &str = "nuphy://lighting/current";
const URI_SETTINGS_CURRENT: &str = "nuphy://settings/current";
const URI_MACROS_CURRENT: &str = "nuphy://macros/current";
const URI_REF_KEYCODES: &str = "nuphy://reference/keycodes";
const URI_REF_POSITIONS: &str = "nuphy://reference/positions";
const URI_REF_EFFECTS: &str = "nuphy://reference/effects";
const URI_BACKUPS_INDEX: &str = "nuphy://backups/index";

fn json_resource(uri: &str, name: &str, description: &str) -> Resource {
    Resource::new(uri, name)
        .with_mime_type("application/json")
        .with_description(description)
}

pub(super) fn list_resources() -> Vec<Resource> {
    vec![
        json_resource(
            URI_DEVICE_INFO,
            "Device Info",
            "Firmware version, OS mode, matrix geometry, and fail-closed device capabilities",
        ),
        json_resource(
            URI_KEYMAP_CURRENT,
            "Current Keymap",
            "All 8 keymap layers, knob bindings, and diffs versus factory defaults",
        ),
        json_resource(
            URI_LIGHTING_CURRENT,
            "Current Lighting",
            "Active OS profile main, side, decorative shape, and per-key RGB state",
        ),
        json_resource(
            URI_SETTINGS_CURRENT,
            "Current Settings",
            "Sleep timer configuration, preserved reserved byte, and accessory mode",
        ),
        json_resource(
            URI_MACROS_CURRENT,
            "Current Macros",
            "Active OS profile macro slots and 496-action pool usage",
        ),
        json_resource(
            URI_REF_KEYCODES,
            "Reference Keycodes",
            "Supported QMK/NuPhy keycodes, aliases, MO(n), and MACRO(id) bindings",
        ),
        json_resource(
            URI_REF_POSITIONS,
            "Reference Positions",
            "Air75 V3 6x16 matrix key positions and rotary knob extra slots",
        ),
        json_resource(
            URI_REF_EFFECTS,
            "Reference Lighting Effects",
            "Main effects, side effects, 22-byte decorative shapes, and parameter bounds",
        ),
        json_resource(
            URI_BACKUPS_INDEX,
            "Backups Index",
            "Backup directory path and index of atomic pre-mutation snapshots",
        ),
    ]
}

fn encode_json_resource<T: Serialize>(
    uri: &str,
    payload: &T,
) -> Result<ReadResourceResult, ErrorData> {
    let text = serde_json::to_string_pretty(payload).map_err(|err| {
        ErrorData::internal_error(format!("serialize resource {uri}: {err}"), None)
    })?;
    Ok(ReadResourceResult::new(vec![
        ResourceContents::text(text, uri).with_mime_type("application/json"),
    ]))
}

async fn read_blocking<F, T>(uri: String, f: F) -> Result<ReadResourceResult, ErrorData>
where
    F: FnOnce() -> crate::error::Result<T> + Send + 'static,
    T: Serialize + Send + 'static,
{
    let outcome = tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| ErrorData::internal_error(format!("worker task failed: {err}"), None))?;
    match outcome {
        Ok(payload) => encode_json_resource(&uri, &payload),
        Err(err) => Err(ErrorData::internal_error(err.to_string(), None)),
    }
}

pub(super) async fn read_resource(
    session: &Arc<HidSession>,
    store: &Arc<BackupStore>,
    uri: &str,
) -> Result<ReadResourceResult, ErrorData> {
    match uri {
        URI_DEVICE_INFO => {
            let s = Arc::clone(session);
            read_blocking(uri.to_owned(), move || {
                let info = s.refresh_device_info()?;
                Ok(DeviceInfoDto::from(&info))
            })
            .await
        }
        URI_KEYMAP_CURRENT => {
            let s = Arc::clone(session);
            read_blocking(uri.to_owned(), move || {
                let view = domain::get_keymap(&s, None, false)?;
                Ok(KeymapResourceDto::from_view(&view))
            })
            .await
        }
        URI_LIGHTING_CURRENT => {
            let s = Arc::clone(session);
            read_blocking(uri.to_owned(), move || {
                let view = domain::get_lighting(&s, None)?;
                Ok(LightingDto::from(&view))
            })
            .await
        }
        URI_SETTINGS_CURRENT => {
            let s = Arc::clone(session);
            read_blocking(uri.to_owned(), move || {
                let snap = domain::get_settings(&s)?;
                Ok(SettingsDto::from(&snap))
            })
            .await
        }
        URI_MACROS_CURRENT => {
            let s = Arc::clone(session);
            read_blocking(uri.to_owned(), move || {
                let view = domain::list_macros(&s, None)?;
                Ok(MacrosDto::from(&view))
            })
            .await
        }
        URI_REF_KEYCODES => encode_json_resource(uri, &build_reference_keycodes()),
        URI_REF_POSITIONS => encode_json_resource(uri, &build_reference_positions()),
        URI_REF_EFFECTS => encode_json_resource(uri, &build_reference_effects()),
        URI_BACKUPS_INDEX => {
            let st = Arc::clone(store);
            read_blocking(uri.to_owned(), move || {
                let entries = domain::list_backups(&st)?;
                Ok(BackupsListDto {
                    backup_dir: st.base_dir().display().to_string(),
                    backups: entries.iter().map(BackupMetadataDto::from).collect(),
                })
            })
            .await
        }
        _ => Err(ErrorData::resource_not_found(
            format!("unknown resource URI: {uri}"),
            None,
        )),
    }
}
