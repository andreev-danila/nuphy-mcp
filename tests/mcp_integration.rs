use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nuphy_mcp::domain::BackupStore;
use nuphy_mcp::error::{Error, Result as CrateResult};
use nuphy_mcp::hid::{HidSession, MockFault, MockTransport, Transport};
use nuphy_mcp::mcp::NuphyMcpServer;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ClientConfig, ReadResourceRequestParams,
    ResourceContents,
};
use rmcp::service::{RoleClient, RunningService};
use rmcp::{ClientHandler, ServiceExt};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> TestResult<Self> {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test_mcp_integration")
            .join(format!("{label}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct SharedMockTransport(Arc<Mutex<MockTransport>>);

impl Transport for SharedMockTransport {
    fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> CrateResult<[u8; 64]> {
        self.0
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
            .exchange(request, expected_cmd)
    }

    fn reconnect(&mut self) -> CrateResult<()> {
        self.0
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?
            .reconnect()
    }
}

#[derive(Debug, Clone, Default)]
struct TestClientHandler;

impl ClientHandler for TestClientHandler {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default()
    }
}

struct McpHarness {
    temp: TempDirGuard,
    mock: Arc<Mutex<MockTransport>>,
    client: RunningService<RoleClient, TestClientHandler>,
    server_task: JoinHandle<TestResult>,
}

impl McpHarness {
    async fn start(label: &str, transport: MockTransport) -> TestResult<Self> {
        let temp = TempDirGuard::new(label)?;
        let store = Arc::new(BackupStore::new(temp.path()));
        let mock = Arc::new(Mutex::new(transport));
        let session = Arc::new(HidSession::from_transport(SharedMockTransport(Arc::clone(
            &mock,
        ))));
        let server = NuphyMcpServer::new(session, store);
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let server_task: JoinHandle<TestResult> = tokio::spawn(async move {
            let running = server.serve(server_io).await?;
            let _ = running.waiting().await?;
            Ok(())
        });
        let client = TestClientHandler.serve(client_io).await?;
        Ok(Self {
            temp,
            mock,
            client,
            server_task,
        })
    }

    fn backup_dir(&self) -> &Path {
        self.temp.path()
    }

    async fn call_tool(&self, name: &str, args: Value) -> TestResult<CallToolResult> {
        let obj = args
            .as_object()
            .cloned()
            .ok_or_else(|| "tool args must be JSON object".to_owned())?;
        let params = CallToolRequestParams::new(name.to_owned()).with_arguments(obj);
        Ok(self.client.call_tool(params).await?)
    }

    async fn call_ok_json(&self, name: &str, args: Value) -> TestResult<Value> {
        let res = self.call_tool(name, args).await?;
        if res.is_error.unwrap_or(false) {
            return Err(format!("expected {name} to succeed, got error: {res:?}").into());
        }
        extract_tool_json(&res)
    }

    async fn call_err_json(&self, name: &str, args: Value) -> TestResult<Value> {
        let res = self.call_tool(name, args).await?;
        if !res.is_error.unwrap_or(false) {
            return Err(format!("expected {name} to return isError=true, got: {res:?}").into());
        }
        extract_tool_json(&res)
    }

    async fn read_resource_json(&self, uri: &str) -> TestResult<Value> {
        let params = ReadResourceRequestParams::new(uri.to_owned());
        let res = self.client.read_resource(params).await?;
        let first = res
            .contents
            .first()
            .ok_or_else(|| format!("resource {uri} returned empty contents"))?;
        match first {
            ResourceContents::TextResourceContents {
                uri: ret_uri,
                mime_type,
                text,
                ..
            } => {
                if ret_uri != uri {
                    return Err(format!("expected uri {uri}, got {ret_uri}").into());
                }
                if mime_type.as_deref() != Some("application/json") {
                    return Err(
                        format!("expected application/json mimeType, got {mime_type:?}").into(),
                    );
                }
                Ok(serde_json::from_str(text)?)
            }
            _ => Err(format!("expected text contents for {uri}").into()),
        }
    }

    async fn shutdown(self) -> TestResult {
        self.client.cancel().await?;
        self.server_task.await??;
        Ok(())
    }
}

fn extract_tool_json(res: &CallToolResult) -> TestResult<Value> {
    if let Some(structured) = &res.structured_content {
        return Ok(structured.clone());
    }
    let text = res
        .content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.as_str())
        .ok_or_else(|| "tool result missing structured_content and text content".to_owned())?;
    Ok(serde_json::from_str(text)?)
}

fn str_field<'a>(val: &'a Value, field: &str) -> TestResult<&'a str> {
    val.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field '{field}' in {val}").into())
}

fn bool_field(val: &Value, field: &str) -> TestResult<bool> {
    val.get(field)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("missing bool field '{field}' in {val}").into())
}

fn u64_field(val: &Value, field: &str) -> TestResult<u64> {
    val.get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing u64 field '{field}' in {val}").into())
}

fn array_field<'a>(val: &'a Value, field: &str) -> TestResult<&'a Vec<Value>> {
    val.get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing array field '{field}' in {val}").into())
}

#[tokio::test]
async fn mcp_initialize_and_discovery() -> TestResult {
    let harness = McpHarness::start("init_disc", MockTransport::fw_2_0_0_7()).await?;

    let peer_info = harness
        .client
        .peer_info()
        .ok_or_else(|| "missing peer_info after initialize".to_owned())?;
    let server_name = peer_info
        .server_info
        .as_ref()
        .map(|s| s.name.as_str())
        .ok_or_else(|| "missing serverInfo".to_owned())?;
    assert_eq!(server_name, "nuphy-mcp");
    assert!(peer_info.capabilities.tools.is_some());
    assert!(peer_info.capabilities.resources.is_some());

    let tools = harness.client.list_tools(None).await?;
    assert_eq!(tools.tools.len(), 15);
    let actual_tools: BTreeSet<&str> = tools.tools.iter().map(|t| t.name.as_ref()).collect();
    let expected_tools: BTreeSet<&str> = [
        "get_device_state",
        "get_keymap",
        "update_keymap",
        "reset_keymap_layer",
        "get_lighting",
        "set_lighting",
        "set_per_key_rgb",
        "restore_lighting",
        "get_settings",
        "update_settings",
        "list_macros",
        "upsert_macro",
        "delete_macro",
        "list_backups",
        "restore_backup",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual_tools, expected_tools);
    for tool in &tools.tools {
        assert!(tool.description.as_deref().is_some_and(|d| !d.is_empty()));
        assert_eq!(
            tool.input_schema.get("type").and_then(Value::as_str),
            Some("object")
        );
    }
    assert_lighting_tool_schemas(&tools.tools)?;

    let resources = harness.client.list_resources(None).await?;
    assert_eq!(resources.resources.len(), 9);
    let actual_uris: BTreeSet<&str> = resources.resources.iter().map(|r| r.uri.as_str()).collect();
    let expected_uris: BTreeSet<&str> = [
        "nuphy://device/info",
        "nuphy://keymap/current",
        "nuphy://lighting/current",
        "nuphy://settings/current",
        "nuphy://macros/current",
        "nuphy://reference/keycodes",
        "nuphy://reference/positions",
        "nuphy://reference/effects",
        "nuphy://backups/index",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual_uris, expected_uris);
    for res in &resources.resources {
        assert_eq!(res.mime_type.as_deref(), Some("application/json"));
    }

    harness.shutdown().await
}

#[tokio::test]
async fn mcp_read_all_9_resources() -> TestResult {
    let harness = McpHarness::start("read_9_res", MockTransport::fw_2_0_0_7()).await?;

    let dev = harness.read_resource_json("nuphy://device/info").await?;
    assert!(bool_field(&dev, "connected")?);
    assert_eq!(str_field(&dev, "firmware_version")?, "2.0.0.7");
    assert_eq!(str_field(&dev, "os_mode")?, "mac");
    let caps = dev.get("capabilities").ok_or("missing capabilities")?;
    assert!(bool_field(caps, "per_key_rgb")?);
    assert_eq!(u64_field(caps, "light_state_len")?, 22);

    let keymap = harness.read_resource_json("nuphy://keymap/current").await?;
    assert_eq!(str_field(&keymap, "os_mode")?, "mac");
    let layers = keymap
        .get("layers")
        .and_then(Value::as_object)
        .ok_or("missing layers")?;
    for expected in [
        "mac.base",
        "mac.fn",
        "mac.fn1",
        "mac.fn2",
        "mac.fn3",
        "windows.base",
    ] {
        assert!(layers.contains_key(expected), "missing layer {expected}");
    }
    let knob = keymap
        .get("knob")
        .and_then(Value::as_object)
        .ok_or("missing knob")?;
    for k in ["cw", "ccw", "press"] {
        assert!(knob.contains_key(k));
    }
    assert!(array_field(&keymap, "modified_vs_default")?.is_empty());

    let lighting = harness
        .read_resource_json("nuphy://lighting/current")
        .await?;
    assert_eq!(u64_field(&lighting, "byte_len")?, 22);
    assert!(lighting.get("decorative").is_some_and(Value::is_object));

    let settings = harness
        .read_resource_json("nuphy://settings/current")
        .await?;
    assert_eq!(u64_field(&settings, "reserved_byte")?, 4);
    assert_eq!(str_field(&settings, "accessory")?, "knob");

    let macros = harness.read_resource_json("nuphy://macros/current").await?;
    assert_eq!(u64_field(&macros, "max_slots")?, 32);
    assert_eq!(u64_field(&macros, "max_actions")?, 496);
    assert_eq!(u64_field(&macros, "free_actions")?, 496);

    let keycodes = harness
        .read_resource_json("nuphy://reference/keycodes")
        .await?;
    let kc_names: BTreeSet<&str> = array_field(&keycodes, "keycodes")?
        .iter()
        .filter_map(|item| item.get("name").and_then(Value::as_str))
        .collect();
    for expected in ["A", "ESC", "CAPS", "LCTRL", "MUTE", "MO(1)", "MACRO(0)"] {
        assert!(kc_names.contains(expected), "missing keycode {expected}");
    }

    let positions = harness
        .read_resource_json("nuphy://reference/positions")
        .await?;
    assert_eq!(u64_field(&positions, "rows")?, 6);
    assert_eq!(u64_field(&positions, "cols")?, 16);
    assert!(array_field(&positions, "keys")?.len() >= 84);
    let extra_names: BTreeSet<&str> = array_field(&positions, "extras")?
        .iter()
        .filter_map(|item| item.get("name").and_then(Value::as_str))
        .collect();
    assert!(extra_names.contains("KNOB_CW"));
    assert!(extra_names.contains("KNOB_CCW"));

    let effects = harness
        .read_resource_json("nuphy://reference/effects")
        .await?;
    assert!(!array_field(&effects, "main_effects")?.is_empty());
    assert!(!array_field(&effects, "side_effects")?.is_empty());
    let bounds = effects.get("bounds").ok_or("missing bounds")?;
    assert_eq!(bounds.get("brightness"), Some(&json!([0, 100])));

    let backups = harness.read_resource_json("nuphy://backups/index").await?;
    assert!(array_field(&backups, "backups")?.is_empty());

    for bad_uri in [
        "",
        "file:///etc/passwd",
        "nuphy://device/info/",
        "nuphy://nope",
    ] {
        let err = harness
            .client
            .read_resource(ReadResourceRequestParams::new(bad_uri.to_owned()))
            .await;
        assert!(err.is_err(), "expected error for {bad_uri}");
    }

    harness.shutdown().await
}

#[tokio::test]
async fn mcp_dry_run_zero_writes_zero_backups() -> TestResult {
    let harness = McpHarness::start("dry_run", MockTransport::fw_2_0_0_7()).await?;

    let seeded = harness
        .call_ok_json("update_settings", json!({ "level1_minutes": 14 }))
        .await?;
    let real_bak = str_field(&seeded, "backup_id")?.to_owned();
    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": real_bak }))
        .await?;
    // Verify dry_run across all mutating tools leaves backup count unchanged and device state unaltered.
    let before_count = array_field(
        &harness.call_ok_json("list_backups", json!({})).await?,
        "backups",
    )?
    .len();

    let calls = [
        (
            "update_settings",
            json!({ "level1_minutes": 21, "dry_run": true }),
        ),
        (
            "set_lighting",
            json!({ "side": { "color": "#112233" }, "dry_run": true }),
        ),
        (
            "set_per_key_rgb",
            json!({ "keys": { "W": "#ff0000" }, "dry_run": true }),
        ),
        (
            "update_keymap",
            json!({ "changes": [{ "layer": "mac.fn3", "key": "F12", "action": "MUTE" }], "dry_run": true }),
        ),
        (
            "upsert_macro",
            json!({ "macro_id": 15, "steps": [{ "type": "tap", "key": "A" }], "dry_run": true }),
        ),
    ];

    for (tool, args) in calls {
        let out = harness.call_ok_json(tool, args).await?;
        assert!(!bool_field(&out, "applied")?);
        assert!(!bool_field(&out, "verified")?);
        assert_eq!(out.get("backup_id"), Some(&Value::Null));
        assert!(!array_field(&out, "diff")?.is_empty());
    }

    // Mutate settings, then test restore_backup dry_run and reset_keymap_layer dry_run (confirm: false).
    let km = harness
        .call_ok_json(
            "update_keymap",
            json!({ "changes": [{ "layer": "mac.fn3", "key": "F12", "action": "MUTE" }] }),
        )
        .await?;
    let km_bak = str_field(&km, "backup_id")?.to_owned();
    let count_after_km = before_count + 1;

    let reset_dry = harness
        .call_ok_json(
            "reset_keymap_layer",
            json!({ "target": "mac.fn3", "confirm": false, "dry_run": true }),
        )
        .await?;
    assert!(!bool_field(&reset_dry, "applied")?);
    assert_eq!(reset_dry.get("backup_id"), Some(&Value::Null));
    assert!(!array_field(&reset_dry, "diff")?.is_empty());

    let restore_dry = harness
        .call_ok_json(
            "restore_backup",
            json!({ "backup_id": km_bak, "dry_run": true }),
        )
        .await?;
    assert!(!bool_field(&restore_dry, "applied")?);
    assert_eq!(restore_dry.get("backup_id"), Some(&Value::Null));
    assert!(!array_field(&restore_dry, "diff")?.is_empty());

    let after_count = array_field(
        &harness.call_ok_json("list_backups", json!({})).await?,
        "backups",
    )?
    .len();
    assert_eq!(after_count, count_after_km);

    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": km_bak }))
        .await?;
    harness.shutdown().await
}

#[tokio::test]
async fn mcp_settings_and_accessory_roundtrip() -> TestResult {
    let harness = McpHarness::start("settings_rt", MockTransport::fw_2_0_0_7()).await?;

    let baseline = harness.call_ok_json("get_settings", json!({})).await?;
    assert_eq!(u64_field(&baseline, "reserved_byte")?, 4);
    assert_eq!(str_field(&baseline, "accessory")?, "knob");

    let updated = harness
        .call_ok_json(
            "update_settings",
            json!({
                "auto_sleep": false,
                "level1_minutes": 10,
                "level2_minutes": 30,
                "accessory": "button"
            }),
        )
        .await?;
    assert!(bool_field(&updated, "applied")?);
    assert!(bool_field(&updated, "verified")?);
    let bak_id = str_field(&updated, "backup_id")?.to_owned();

    let current = harness.call_ok_json("get_settings", json!({})).await?;
    assert!(!bool_field(&current, "auto_sleep")?);
    assert_eq!(u64_field(&current, "level1_minutes")?, 10);
    assert_eq!(u64_field(&current, "level2_minutes")?, 30);
    assert_eq!(u64_field(&current, "reserved_byte")?, 4);
    assert_eq!(str_field(&current, "accessory")?, "button");

    let listed = harness.call_ok_json("list_backups", json!({})).await?;
    let backups = array_field(&listed, "backups")?;
    assert_eq!(backups.len(), 1);
    let first = backups.first().ok_or("missing backup entry")?;
    assert_eq!(str_field(first, "category")?, "settings");
    assert!(!str_field(first, "timestamp")?.is_empty());

    let restored = harness
        .call_ok_json("restore_backup", json!({ "backup_id": bak_id }))
        .await?;
    assert!(bool_field(&restored, "applied")?);
    assert!(bool_field(&restored, "verified")?);

    let after = harness.call_ok_json("get_settings", json!({})).await?;
    assert_eq!(after, baseline);

    harness.shutdown().await
}

#[tokio::test]
async fn mcp_lighting_and_per_key_rgb_roundtrip() -> TestResult {
    let harness = McpHarness::start("lighting_rt", MockTransport::fw_2_0_0_7()).await?;

    let baseline = harness.call_ok_json("get_lighting", json!({})).await?;

    let side_upd = harness
        .call_ok_json(
            "set_lighting",
            json!({ "side": { "effect": "static", "color": "#0044ff", "brightness": 20 } }),
        )
        .await?;
    assert!(bool_field(&side_upd, "applied")?);
    assert!(bool_field(&side_upd, "verified")?);
    let side_bak = str_field(&side_upd, "backup_id")?.to_owned();

    let after_side = harness.call_ok_json("get_lighting", json!({})).await?;
    assert_eq!(after_side.get("main"), baseline.get("main"));
    let side_obj = after_side.get("side").ok_or("missing side")?;
    assert_eq!(str_field(side_obj, "color")?, "#0044ff");
    assert_eq!(u64_field(side_obj, "brightness")?, 20);

    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": side_bak }))
        .await?;
    assert_eq!(
        harness.call_ok_json("get_lighting", json!({})).await?,
        baseline
    );

    let pk_upd = harness
        .call_ok_json(
            "set_per_key_rgb",
            json!({ "keys": { "W": "#ff0000", "A": "#00ff00" } }),
        )
        .await?;
    assert!(bool_field(&pk_upd, "applied")?);
    assert!(bool_field(&pk_upd, "verified")?);

    let after_pk = harness.call_ok_json("get_lighting", json!({})).await?;
    let pk_view = after_pk.get("per_key_rgb").ok_or("missing per_key_rgb")?;
    assert_eq!(u64_field(pk_view, "non_black_count")?, 2);

    let restored_pk = harness.call_ok_json("restore_lighting", json!({})).await?;
    assert!(bool_field(&restored_pk, "applied")?);
    assert!(bool_field(&restored_pk, "verified")?);

    let final_light = harness.call_ok_json("get_lighting", json!({})).await?;
    let final_pk = final_light
        .get("per_key_rgb")
        .ok_or("missing per_key_rgb")?;
    assert_eq!(u64_field(final_pk, "non_black_count")?, 0);
    assert_eq!(final_light, baseline);

    harness.shutdown().await
}

#[tokio::test]
async fn mcp_keymap_knob_and_confirm_gate_roundtrip() -> TestResult {
    let harness = McpHarness::start("keymap_rt", MockTransport::fw_2_0_0_7()).await?;

    let base_layer = harness
        .call_ok_json("get_keymap", json!({ "layer": "mac.base" }))
        .await?;
    let base_keys = base_layer
        .get("keys")
        .and_then(Value::as_object)
        .ok_or("missing keys")?;
    assert!(base_keys.len() >= 84);
    assert!(base_keys.contains_key("CAPS"));
    assert!(base_keys.contains_key("ESC"));

    let changed = harness
        .call_ok_json("get_keymap", json!({ "changed_only": true }))
        .await?;
    assert!(array_field(&changed, "changes")?.is_empty());

    let upd = harness
        .call_ok_json(
            "update_keymap",
            json!({
                "changes": [
                    { "layer": "mac.fn3", "key": "F12", "action": "MUTE" },
                    { "layer": "mac.fn3", "key": "RCTRL", "action": "MO(2)" },
                    { "layer": "mac.fn3", "key": "KNOB_CW", "action": "VOL_UP" },
                    { "layer": "mac.fn3", "key": "KNOB_CCW", "action": "VOL_DOWN" },
                    { "layer": "mac.fn3", "key": "KNOB", "action": "MUTE" }
                ]
            }),
        )
        .await?;
    assert!(bool_field(&upd, "applied")?);
    assert!(bool_field(&upd, "verified")?);
    let bak_id = str_field(&upd, "backup_id")?.to_owned();

    let fn3 = harness
        .call_ok_json("get_keymap", json!({ "layer": "mac.fn3" }))
        .await?;
    let fn3_keys = fn3.get("keys").ok_or("missing keys")?;
    assert_eq!(str_field(fn3_keys, "F12")?, "MUTE");
    assert_eq!(str_field(fn3_keys, "RCTRL")?, "MO(2)");
    let fn3_knob = fn3.get("knob").ok_or("missing knob")?;
    assert_eq!(str_field(fn3_knob, "cw")?, "VOL_UP");
    assert_eq!(str_field(fn3_knob, "ccw")?, "VOL_DOWN");
    assert_eq!(str_field(fn3_knob, "press")?, "MUTE");

    let unconfirmed = harness
        .call_err_json(
            "reset_keymap_layer",
            json!({ "target": "mac.fn3", "confirm": false, "dry_run": false }),
        )
        .await?;
    assert_eq!(str_field(&unconfirmed, "error")?, "validation_error");

    let reset_ok = harness
        .call_ok_json(
            "reset_keymap_layer",
            json!({ "target": "mac.fn3", "confirm": true }),
        )
        .await?;
    assert!(bool_field(&reset_ok, "applied")?);
    assert!(bool_field(&reset_ok, "verified")?);

    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": bak_id }))
        .await?;
    let final_changed = harness
        .call_ok_json("get_keymap", json!({ "changed_only": true }))
        .await?;
    assert!(array_field(&final_changed, "changes")?.is_empty());

    harness.shutdown().await
}

#[tokio::test]
async fn mcp_macro_lifecycle_and_dangling_reference_warning() -> TestResult {
    let harness = McpHarness::start("macros_rt", MockTransport::fw_2_0_0_7()).await?;

    let upserted = harness
        .call_ok_json(
            "upsert_macro",
            json!({
                "macro_id": 10,
                "steps": [
                    { "type": "key_down", "key": "LSHIFT" },
                    { "type": "tap", "key": "H" },
                    { "type": "delay_ms", "ms": 15 },
                    { "type": "key_up", "key": "LSHIFT" },
                    { "type": "text", "text": "i" }
                ],
                "repeat_mode": "once"
            }),
        )
        .await?;
    assert!(bool_field(&upserted, "applied")?);
    assert!(bool_field(&upserted, "verified")?);
    let mac_bak = str_field(&upserted, "backup_id")?.to_owned();

    let listed = harness.call_ok_json("list_macros", json!({})).await?;
    assert_eq!(u64_field(&listed, "free_actions")?, 490);
    let slot_ids: Vec<u64> = array_field(&listed, "macros")?
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_u64))
        .collect();
    assert_eq!(slot_ids, vec![10]);

    let km = harness
        .call_ok_json(
            "update_keymap",
            json!({ "changes": [{ "layer": "mac.fn3", "key": "F12", "action": "MACRO(10)" }] }),
        )
        .await?;
    let km_bak = str_field(&km, "backup_id")?.to_owned();

    let dry_del = harness
        .call_ok_json("delete_macro", json!({ "macro_id": 10, "dry_run": true }))
        .await?;
    assert!(!bool_field(&dry_del, "applied")?);
    let dry_refs = array_field(&dry_del, "referencing_keys")?;
    assert_eq!(dry_refs.len(), 1);
    let first_ref = dry_refs.first().ok_or("missing ref")?;
    assert_eq!(str_field(first_ref, "key")?, "F12");
    assert_eq!(str_field(first_ref, "layer_name")?, "mac.fn3");

    let del = harness
        .call_ok_json("delete_macro", json!({ "macro_id": 10, "dry_run": false }))
        .await?;
    assert!(bool_field(&del, "applied")?);
    assert!(bool_field(&del, "verified")?);
    assert_eq!(array_field(&del, "referencing_keys")?.len(), 1);

    let after_del = harness.call_ok_json("list_macros", json!({})).await?;
    assert_eq!(u64_field(&after_del, "free_actions")?, 496);

    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": km_bak }))
        .await?;
    let _ = harness
        .call_ok_json("restore_backup", json!({ "backup_id": mac_bak }))
        .await?;
    harness.shutdown().await
}

#[tokio::test]
async fn mcp_firmware_capability_gating_and_validation_errors() -> TestResult {
    // 1. FW 1.0.14.6: rejects per_key_rgb and decorative shape lighting.
    let h14 = McpHarness::start("fw_10146", MockTransport::fw_1_0_14_6()).await?;
    let pk_err = h14
        .call_err_json("set_per_key_rgb", json!({ "keys": { "W": "#ff0000" } }))
        .await?;
    assert_eq!(str_field(&pk_err, "error")?, "firmware_unsupported");
    let dec_err = h14
        .call_err_json("set_lighting", json!({ "decorative": { "shape_id": 1 } }))
        .await?;
    assert_eq!(str_field(&dec_err, "error")?, "firmware_unsupported");
    assert!(
        array_field(
            &h14.call_ok_json("list_backups", json!({})).await?,
            "backups"
        )?
        .is_empty()
    );
    h14.shutdown().await?;

    // 2. FW 1.0.16.6: allows per_key_rgb dry_run, rejects decorative shape lighting.
    let h16 = McpHarness::start("fw_10166", MockTransport::fw_1_0_16_6()).await?;
    let pk_dry = h16
        .call_ok_json(
            "set_per_key_rgb",
            json!({ "keys": { "W": "#ff0000" }, "dry_run": true }),
        )
        .await?;
    assert!(!bool_field(&pk_dry, "applied")?);
    let dec_err16 = h16
        .call_err_json("set_lighting", json!({ "shape": { "shape_id": 2 } }))
        .await?;
    assert_eq!(str_field(&dec_err16, "error")?, "firmware_unsupported");
    h16.shutdown().await?;

    // 3. Unknown FW: fails closed.
    let h_unk = McpHarness::start(
        "fw_unk",
        MockTransport::with_raw_firmware([9, 9, 9, 0xAA, 1, 0, 0, 0]),
    )
    .await?;
    let unk_err = h_unk
        .call_err_json("update_settings", json!({ "level1_minutes": 10 }))
        .await?;
    assert_eq!(str_field(&unk_err, "error")?, "firmware_unsupported");
    h_unk.shutdown().await?;

    // 4. Validation, backup guards, and fault injection on FW 2.0.0.7.
    let h = McpHarness::start("val_errs", MockTransport::fw_2_0_0_7()).await?;
    for (tool, args) in [
        ("update_settings", json!({ "level1_minutes": 4 })),
        ("update_settings", json!({ "level1_minutes": 128 })),
        ("update_settings", json!({ "accessory": "slider" })),
        ("set_per_key_rgb", json!({ "keys": {} })),
        (
            "upsert_macro",
            json!({ "macro_id": 32, "steps": [{ "type": "tap", "key": "A" }] }),
        ),
        (
            "upsert_macro",
            json!({ "macro_id": 0, "steps": [{ "type": "tap", "key": "MO(1)" }] }),
        ),
    ] {
        let err = h.call_err_json(tool, args).await?;
        assert_eq!(str_field(&err, "error")?, "validation_error");
    }

    let trav_err = h
        .call_err_json("restore_backup", json!({ "backup_id": "../evil" }))
        .await?;
    assert_eq!(str_field(&trav_err, "error")?, "backup_error");

    // Cross-OS backup guard: create backup, switch mock OS mode to Windows, try restore -> backup_error.
    let bak = h
        .call_ok_json("update_settings", json!({ "level1_minutes": 11 }))
        .await?;
    let bak_id = str_field(&bak, "backup_id")?.to_owned();
    {
        let mut guard = h
            .mock
            .lock()
            .map_err(|_| "mock mutex poisoned".to_owned())?;
        guard.set_os_mode(nuphy_mcp::protocol::OsMode::Windows);
    }
    let os_err = h
        .call_err_json("restore_backup", json!({ "backup_id": bak_id }))
        .await?;
    assert_eq!(str_field(&os_err, "error")?, "backup_error");

    // Fault injection: Timeout on write maps to "timeout".
    {
        let mut guard = h
            .mock
            .lock()
            .map_err(|_| "mock mutex poisoned".to_owned())?;
        guard.set_os_mode(nuphy_mcp::protocol::OsMode::Mac);
        guard.push_fault(MockFault::Timeout);
        guard.push_fault(MockFault::Timeout);
    }
    let timeout_err = h.call_err_json("get_settings", json!({})).await?;
    assert_eq!(str_field(&timeout_err, "error")?, "timeout");

    h.shutdown().await
}

fn read_pure_json_line(reader: &mut BufReader<std::process::ChildStdout>) -> TestResult<Value> {
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err("unexpected EOF on child stdout".into());
    }
    assert!(!line.contains('\r'), "CR found in stdout line: {line:?}");
    assert!(line.ends_with('\n'), "stdout line missing LF: {line:?}");
    assert!(!line.contains('\x1b'), "ANSI escape in stdout: {line:?}");
    let trimmed = line.trim_end_matches('\n');
    assert!(!trimmed.is_empty(), "blank line on stdout");
    let parsed: Value = serde_json::from_str(trimmed)?;
    assert_eq!(parsed.get("jsonrpc").and_then(Value::as_str), Some("2.0"));
    Ok(parsed)
}

fn send_pipelined_stdio_requests(stdin: &mut std::process::ChildStdin) -> TestResult {
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list", "params": {} })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/read", "params": { "uri": "nuphy://device/info" } })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "update_settings", "arguments": { "level1_minutes": 12 } } })
    )?;
    writeln!(stdin, "{{bad json")?;
    writeln!(stdin, "{{\"foo\":\"bar\"}}")?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 6, "method": "nope/method", "params": {} })
    )?;
    stdin.flush()?;
    Ok(())
}

fn verify_pipelined_stdio_responses(
    reader: &mut BufReader<std::process::ChildStdout>,
) -> TestResult<Option<String>> {
    let mut seen_parse_err = false;
    let mut seen_unknown_method = false;
    let mut bak_id: Option<String> = None;

    for _ in 0..6 {
        let resp = read_pure_json_line(reader)?;
        match resp.get("id").and_then(Value::as_i64) {
            Some(2) => assert_eq!(
                resp.pointer("/result/tools")
                    .and_then(Value::as_array)
                    .map(Vec::len),
                Some(15)
            ),
            Some(3) => assert_eq!(
                resp.pointer("/result/resources")
                    .and_then(Value::as_array)
                    .map(Vec::len),
                Some(9)
            ),
            Some(4) => assert!(resp.pointer("/result/contents/0/text").is_some()),
            Some(5) => {
                bak_id = resp
                    .pointer("/result/structuredContent/backup_id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                assert!(bak_id.is_some());
            }
            Some(6) => {
                assert_eq!(
                    resp.pointer("/error/code").and_then(Value::as_i64),
                    Some(-32601)
                );
                seen_unknown_method = true;
            }
            None => {
                assert_eq!(
                    resp.pointer("/error/code").and_then(Value::as_i64),
                    Some(-32600)
                );
                seen_parse_err = true;
            }
            other => return Err(format!("unexpected response id {other:?}: {resp}").into()),
        }
    }
    assert!(seen_parse_err);
    assert!(seen_unknown_method);
    Ok(bak_id)
}

#[test]
fn subprocess_serve_mock_stdio_handshake_and_stdout_purity() -> TestResult {
    let temp = TempDirGuard::new("subproc_stdio")?;
    let bin = env!("CARGO_BIN_EXE_nuphy-mcp");
    let mut child = Command::new(bin)
        .args(["serve", "--mock", "--backup-dir"])
        .arg(temp.path())
        .env("RUST_LOG", "debug")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("missing child stdin")?;
    let stdout = child.stdout.take().ok_or("missing child stdout")?;
    let stderr = child.stderr.take().ok_or("missing child stderr")?;

    let stderr_handle = std::thread::spawn(move || -> String {
        let mut buf = String::new();
        let mut reader = BufReader::new(stderr);
        let _ = std::io::Read::read_to_string(&mut reader, &mut buf);
        buf
    });

    let mut reader = BufReader::new(stdout);
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1.0" }
        }
    });
    writeln!(stdin, "{init_req}")?;
    stdin.flush()?;
    let init_resp = read_pure_json_line(&mut reader)?;
    assert_eq!(init_resp.get("id"), Some(&json!(1)));
    assert_eq!(
        init_resp
            .pointer("/result/serverInfo/name")
            .and_then(Value::as_str),
        Some("nuphy-mcp")
    );

    send_pipelined_stdio_requests(&mut stdin)?;
    let bak_id = verify_pipelined_stdio_responses(&mut reader)?;

    if let Some(id) = bak_id {
        writeln!(
            stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "restore_backup", "arguments": { "backup_id": id } } })
        )?;
        stdin.flush()?;
        let restore_resp = read_pure_json_line(&mut reader)?;
        assert_eq!(
            restore_resp.pointer("/result/structuredContent/verified"),
            Some(&json!(true))
        );
    }

    drop(stdin);
    let status = child.wait()?;
    assert!(status.success());

    let mut trailing = String::new();
    let eof_bytes = reader.read_line(&mut trailing)?;
    assert_eq!(eof_bytes, 0);

    let stderr_text = stderr_handle
        .join()
        .map_err(|_| "stderr reader panicked".to_owned())?;
    assert!(
        !stderr_text.is_empty(),
        "expected tracing output on stderr under RUST_LOG=debug"
    );
    Ok(())
}

#[test]
fn subprocess_cli_help_version_and_invalid_flags() -> TestResult {
    let bin = env!("CARGO_BIN_EXE_nuphy-mcp");

    for (args, needle) in [
        (&["--help"][..], "serve"),
        (&["--version"][..], "nuphy-mcp"),
        (&["serve", "--help"][..], "--backup-dir"),
        (&["probe", "--help"][..], "--json"),
    ] {
        let out = Command::new(bin).args(args).output()?;
        assert!(out.status.success(), "args {args:?} failed");
        let stdout = String::from_utf8(out.stdout)?;
        let stderr = String::from_utf8(out.stderr)?;
        assert!(stdout.contains(needle), "stdout missing {needle}: {stdout}");
        assert!(stderr.is_empty(), "expected empty stderr, got {stderr}");
    }

    for bad_args in [
        &["bogus-cmd"][..],
        &["serve", "--bogus-flag"][..],
        &["serve", "--mock", "--backup-dir"][..],
    ] {
        let out = Command::new(bin).args(bad_args).output()?;
        assert!(!out.status.success(), "expected failure for {bad_args:?}");
        let stdout = String::from_utf8(out.stdout)?;
        let stderr = String::from_utf8(out.stderr)?;
        assert!(stdout.is_empty(), "expected empty stdout, got {stdout}");
        assert!(!stderr.is_empty(), "expected stderr error for {bad_args:?}");
    }

    Ok(())
}

#[tokio::test]
async fn mcp_get_device_state_presets_and_mutation_counters() -> TestResult {
    // 1. FW 2.0.0.7: per_key_rgb=true, decorative present, counters update after mutations.
    let h2007 = McpHarness::start("dev_state_2007", MockTransport::fw_2_0_0_7()).await?;
    let state0 = h2007.call_ok_json("get_device_state", json!({})).await?;
    assert_eq!(
        str_field(
            state0.get("device").ok_or("missing device")?,
            "firmware_version"
        )?,
        "2.0.0.7"
    );
    assert!(bool_field(
        state0
            .pointer("/device/capabilities")
            .ok_or("missing capabilities")?,
        "per_key_rgb"
    )?);
    assert!(
        state0
            .pointer("/lighting/decorative")
            .is_some_and(Value::is_object)
    );
    assert_eq!(u64_field(&state0, "modified_key_count")?, 0);
    assert_eq!(u64_field(&state0, "active_macro_count")?, 0);

    let _ = h2007
        .call_ok_json(
            "update_keymap",
            json!({ "changes": [{ "layer": "mac.fn3", "key": "F12", "action": "MUTE" }] }),
        )
        .await?;
    let _ = h2007
        .call_ok_json(
            "upsert_macro",
            json!({ "macro_id": 2, "steps": [{ "type": "tap", "key": "A" }] }),
        )
        .await?;

    let state1 = h2007.call_ok_json("get_device_state", json!({})).await?;
    assert_eq!(u64_field(&state1, "modified_key_count")?, 1);
    assert_eq!(u64_field(&state1, "active_macro_count")?, 1);
    h2007.shutdown().await?;

    // 2. FW 1.0.14.6: per_key_rgb=false, decorative=null, accessory="button".
    let h10146 = McpHarness::start("dev_state_10146", MockTransport::fw_1_0_14_6()).await?;
    let state14 = h10146.call_ok_json("get_device_state", json!({})).await?;
    assert_eq!(
        str_field(
            state14.get("device").ok_or("missing device")?,
            "firmware_version"
        )?,
        "1.0.14.6"
    );
    assert!(!bool_field(
        state14
            .pointer("/device/capabilities")
            .ok_or("missing capabilities")?,
        "per_key_rgb"
    )?);
    assert_eq!(state14.pointer("/lighting/decorative"), Some(&Value::Null));
    assert_eq!(
        str_field(
            state14.get("settings").ok_or("missing settings")?,
            "accessory"
        )?,
        "button"
    );
    h10146.shutdown().await
}

#[tokio::test]
async fn mcp_lighting_decorative_os_mode_and_validation_edges() -> TestResult {
    let h = McpHarness::start("light_edges", MockTransport::fw_2_0_0_7()).await?;

    // Decorative mutation on 2.0.0.7 using "decorative" and "shape"
    let dec = h
        .call_ok_json(
            "set_lighting",
            json!({ "decorative": { "shape": "Butterfly", "color": "#123456", "speed": 4 } }),
        )
        .await?;
    assert!(bool_field(&dec, "applied")?);
    assert!(bool_field(&dec, "verified")?);
    let dec_bak = str_field(&dec, "backup_id")?.to_owned();
    let cur = h.call_ok_json("get_lighting", json!({})).await?;
    let dec_obj = cur.get("decorative").ok_or("missing decorative")?;
    assert_eq!(str_field(dec_obj, "shape")?, "Butterfly");
    assert_eq!(str_field(dec_obj, "color")?, "#123456");
    assert_eq!(u64_field(dec_obj, "speed")?, 4);

    let _ = h
        .call_ok_json("restore_backup", json!({ "backup_id": dec_bak }))
        .await?;

    // Conflicting shape + decorative
    let conflict_dec = h
        .call_err_json(
            "set_lighting",
            json!({ "shape": { "shape_id": 1 }, "decorative": { "shape_id": 2 } }),
        )
        .await?;
    assert_eq!(str_field(&conflict_dec, "error")?, "validation_error");

    // no_rgb effect (Identify) with is_rgb: true
    let no_rgb_err = h
        .call_err_json(
            "set_lighting",
            json!({ "main": { "effect": "Identify", "is_rgb": true } }),
        )
        .await?;
    assert_eq!(str_field(&no_rgb_err, "error")?, "validation_error");

    // palette > 7
    let pal_err = h
        .call_err_json("set_lighting", json!({ "main": { "palette": 255 } }))
        .await?;
    assert_eq!(str_field(&pal_err, "error")?, "validation_error");

    // os_mode: "windows" vs invalid "linux" on get_lighting & list_macros
    let win_light = h
        .call_ok_json("get_lighting", json!({ "os_mode": "windows" }))
        .await?;
    assert_eq!(str_field(&win_light, "os_mode")?, "windows");
    assert_eq!(u64_field(&win_light, "profile_handle")?, 1);

    let win_macros = h
        .call_ok_json("list_macros", json!({ "os_mode": "windows" }))
        .await?;
    assert_eq!(str_field(&win_macros, "os_mode")?, "windows");

    for (tool, args) in [
        ("get_lighting", json!({ "os_mode": "linux" })),
        ("list_macros", json!({ "os_mode": "linux" })),
        (
            "upsert_macro",
            json!({ "macro_id": 0, "steps": [{ "type": "tap", "key": "A" }], "repeat_mode": "loop" }),
        ),
    ] {
        let err = h.call_err_json(tool, args).await?;
        assert_eq!(str_field(&err, "error")?, "validation_error");
    }

    h.shutdown().await
}

#[tokio::test]
async fn mcp_per_key_rgb_aliases_clear_others_10166_roundtrip_and_knob_errors() -> TestResult {
    // 1. Alias resolution & KNOB_CW / KNOB_RIGHT / conflict errors on 2.0.0.7
    let h2007 = McpHarness::start("pk_aliases", MockTransport::fw_2_0_0_7()).await?;
    let alias_dry = h2007
        .call_ok_json(
            "set_per_key_rgb",
            json!({
                "keys": {
                    "UP_ARROW": "#ff0000",
                    "NUM1": "#00ff00",
                    "KNOB_BTN": "#0000ff"
                },
                "dry_run": true
            }),
        )
        .await?;
    assert!(!bool_field(&alias_dry, "applied")?);
    assert_eq!(array_field(&alias_dry, "diff")?.len(), 3);

    for bad_key in ["KNOB_CW", "KNOB_RIGHT"] {
        let err = h2007
            .call_err_json("set_per_key_rgb", json!({ "keys": { bad_key: "#ff0000" } }))
            .await?;
        assert_eq!(str_field(&err, "error")?, "validation_error");
        assert!(
            str_field(&err, "message")?.contains("no addressable physical LED"),
            "unexpected message for {bad_key}: {err}"
        );
    }

    let knob_conflict = h2007
        .call_err_json(
            "set_per_key_rgb",
            json!({
                "keys": {
                    "KNOB_PRESS": "#111111",
                    "KNOB_CCW": "#222222"
                }
            }),
        )
        .await?;
    assert_eq!(str_field(&knob_conflict, "error")?, "validation_error");
    h2007.shutdown().await?;

    // 2. Actual write + clear_others + SIDE_0 + restore_lighting roundtrip on FW 1.0.16.6
    let h16 = McpHarness::start("pk_10166_rt", MockTransport::fw_1_0_16_6()).await?;
    let baseline = h16.call_ok_json("get_lighting", json!({})).await?;

    let applied = h16
        .call_ok_json(
            "set_per_key_rgb",
            json!({
                "keys": {
                    "SIDE_0": "#00ff00",
                    "UP_ARROW": "#ff0000"
                },
                "clear_others": "#050505"
            }),
        )
        .await?;
    assert!(bool_field(&applied, "applied")?);
    assert!(bool_field(&applied, "verified")?);

    let painted = h16.call_ok_json("get_lighting", json!({})).await?;
    let pk_view = painted.get("per_key_rgb").ok_or("missing per_key_rgb")?;
    assert_eq!(u64_field(pk_view, "non_black_count")?, 104);
    let colors = array_field(pk_view, "colors_hex")?;
    assert_eq!(colors.get(84).and_then(Value::as_str), Some("#00ff00"));
    assert_eq!(colors.get(71).and_then(Value::as_str), Some("#ff0000"));
    assert_eq!(colors.first().and_then(Value::as_str), Some("#050505"));

    let restored = h16.call_ok_json("restore_lighting", json!({})).await?;
    assert!(bool_field(&restored, "applied")?);
    assert!(bool_field(&restored, "verified")?);
    assert_eq!(h16.call_ok_json("get_lighting", json!({})).await?, baseline);
    h16.shutdown().await
}

#[tokio::test]
async fn mcp_transient_fault_recovery_and_corrupt_index_isolation() -> TestResult {
    let h = McpHarness::start("fault_recov", MockTransport::fw_2_0_0_7()).await?;

    // Inject transient Disconnected fault before a read -> HidSession reconnects and succeeds.
    {
        let mut guard = h
            .mock
            .lock()
            .map_err(|_| "mock mutex poisoned".to_owned())?;
        guard.push_fault(MockFault::Disconnected);
    }
    let after_disc = h.call_ok_json("get_settings", json!({})).await?;
    assert_eq!(u64_field(&after_disc, "level1_minutes")?, 6);

    // Inject transient KeyInvalidated fault -> HidSession re-handshakes 0xEE and succeeds.
    {
        let mut guard = h
            .mock
            .lock()
            .map_err(|_| "mock mutex poisoned".to_owned())?;
        guard.push_fault(MockFault::KeyInvalidated(0x55));
    }
    let after_key = h.call_ok_json("get_settings", json!({})).await?;
    assert_eq!(u64_field(&after_key, "level2_minutes")?, 24);

    // Corrupt index.json -> nuphy://backups/index returns JSON-RPC -32603,
    // update_settings fails with backup_error and leaves zero orphan entry files,
    // and get_device_state remains healthy.
    fs::write(h.backup_dir().join("index.json"), "{not valid json")?;
    let res_err = h
        .client
        .read_resource(ReadResourceRequestParams::new(
            "nuphy://backups/index".to_owned(),
        ))
        .await;
    assert!(res_err.is_err());

    let save_err = h
        .call_err_json("update_settings", json!({ "level1_minutes": 10 }))
        .await?;
    assert_eq!(str_field(&save_err, "error")?, "backup_error");
    let entries_dir = h.backup_dir().join("entries");
    if entries_dir.exists() {
        assert_eq!(fs::read_dir(&entries_dir)?.count(), 0);
    }

    let healthy = h.call_ok_json("get_device_state", json!({})).await?;
    assert_eq!(
        u64_field(
            healthy.get("settings").ok_or("missing settings")?,
            "level1_minutes"
        )?,
        6
    );
    h.shutdown().await
}

fn assert_lighting_tool_schemas(tools: &[rmcp::model::Tool]) -> TestResult {
    let set_lighting_tool = tools
        .iter()
        .find(|t| t.name.as_ref() == "set_lighting")
        .ok_or("missing set_lighting tool")?;
    let set_lighting_schema = serde_json::to_value(&set_lighting_tool.input_schema)?;
    for field in ["main", "side", "shape", "decorative", "dry_run"] {
        let desc = set_lighting_schema
            .pointer(&format!("/properties/{field}/description"))
            .and_then(Value::as_str);
        assert!(
            desc.is_some_and(|d| !d.trim().is_empty()),
            "set_lighting.properties.{field} missing description: {set_lighting_schema}"
        );
    }
    for (def_name, fields) in [
        (
            "MainLightingPatchDto",
            &[
                "effect",
                "effect_id",
                "brightness",
                "speed",
                "raw_speed",
                "direction",
                "mode_flag",
                "is_rgb",
                "palette",
                "color",
            ][..],
        ),
        (
            "SideLightingPatchDto",
            &[
                "effect",
                "effect_id",
                "brightness",
                "speed",
                "raw_speed",
                "mode_flag",
                "is_rgb",
                "palette",
                "color",
            ][..],
        ),
        (
            "ShapeLightingPatchDto",
            &["shape", "shape_id", "color", "speed", "raw_speed"][..],
        ),
    ] {
        for field in fields {
            let desc = set_lighting_schema
                .pointer(&format!("/$defs/{def_name}/properties/{field}/description"))
                .and_then(Value::as_str);
            assert!(
                desc.is_some_and(|d| !d.trim().is_empty()),
                "set_lighting.$defs.{def_name}.properties.{field} missing description"
            );
        }
    }
    for tool_name in ["set_per_key_rgb", "restore_lighting"] {
        let tool = tools
            .iter()
            .find(|t| t.name.as_ref() == tool_name)
            .ok_or_else(|| format!("missing {tool_name} tool"))?;
        let schema = serde_json::to_value(&tool.input_schema)?;
        let desc = schema
            .pointer("/properties/dry_run/description")
            .and_then(Value::as_str);
        assert!(
            desc.is_some_and(|d| !d.trim().is_empty()),
            "{tool_name}.properties.dry_run missing description"
        );
    }
    Ok(())
}

#[test]
fn subprocess_serve_mock_respects_nuphy_mcp_backup_dir_env() -> TestResult {
    let temp = TempDirGuard::new("env_backup_dir")?;
    let bin = env!("CARGO_BIN_EXE_nuphy-mcp");
    let mut child = Command::new(bin)
        .args(["serve", "--mock"])
        .env("NUPHY_MCP_BACKUP_DIR", temp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("missing child stdin")?;
    let stdout = child.stdout.take().ok_or("missing child stdout")?;
    let mut reader = BufReader::new(stdout);

    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "env-test", "version": "1.0" }
            }
        })
    )?;
    stdin.flush()?;
    let _ = read_pure_json_line(&mut reader)?;

    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": { "uri": "nuphy://backups/index" } })
    )?;
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "update_settings", "arguments": { "level1_minutes": 9 } } })
    )?;
    stdin.flush()?;

    let res_idx = read_pure_json_line(&mut reader)?;
    assert_eq!(res_idx.get("id"), Some(&json!(2)));
    let idx_text = res_idx
        .pointer("/result/contents/0/text")
        .and_then(Value::as_str)
        .ok_or("missing backup index text")?;
    let idx_json: Value = serde_json::from_str(idx_text)?;
    assert_eq!(
        str_field(&idx_json, "backup_dir")?,
        temp.path().to_string_lossy()
    );

    let upd_resp = read_pure_json_line(&mut reader)?;
    assert_eq!(upd_resp.get("id"), Some(&json!(3)));
    let bak_id = upd_resp
        .pointer("/result/structuredContent/backup_id")
        .and_then(Value::as_str)
        .ok_or("missing backup_id")?;
    assert!(temp.path().join("index.json").is_file());
    assert!(
        temp.path()
            .join("entries")
            .join(format!("{bak_id}.bin"))
            .is_file()
    );
    assert!(
        temp.path()
            .join("entries")
            .join(format!("{bak_id}.json"))
            .is_file()
    );

    drop(stdin);
    let status = child.wait()?;
    assert!(status.success());
    Ok(())
}
