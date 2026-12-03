use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::protocol::{FirmwareInfo, OsMode};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static BACKUP_SEQ: AtomicU64 = AtomicU64::new(0);

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Domain category for an atomic keyboard backup entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupCategory {
    Keymap,
    Lighting,
    PerKeyRgb,
    Settings,
    Macros,
    Full,
}

impl BackupCategory {
    const fn slug(self) -> &'static str {
        match self {
            Self::Keymap => "keymap",
            Self::Lighting => "lighting",
            Self::PerKeyRgb => "per_key_rgb",
            Self::Settings => "settings",
            Self::Macros => "macros",
            Self::Full => "full",
        }
    }
}

/// Metadata stored in `index.json` and inside each backup's JSON envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupMetadata {
    pub backup_id: String,
    pub category: BackupCategory,
    pub firmware_version: String,
    pub os_mode: OsMode,
    pub timestamp_utc: String,
    pub byte_len: usize,
    pub sha256: String,
    pub note: Option<String>,
}

/// Complete backup record loaded from disk after SHA-256 verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRecord {
    pub metadata: BackupMetadata,
    pub snapshot: serde_json::Value,
    pub raw_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupEnvelope {
    metadata: BackupMetadata,
    snapshot: serde_json::Value,
}

/// Resolve the default backup directory (`NUPHY_MCP_BACKUP_DIR` or platform user data path).
pub fn default_backup_dir() -> Result<PathBuf> {
    resolve_backup_dir_with(|key| std::env::var_os(key))
}

fn resolve_backup_dir_with<F>(get_env: F) -> Result<PathBuf>
where
    F: Fn(&str) -> Option<std::ffi::OsString>,
{
    if let Some(dir) = non_empty_env_path_with(&get_env, "NUPHY_MCP_BACKUP_DIR") {
        return Ok(dir);
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = non_empty_env_path_with(&get_env, "HOME") {
            return Ok(home
                .join("Library")
                .join("Application Support")
                .join("nuphy-mcp")
                .join("backups"));
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        if let Some(state_home) = non_empty_env_path_with(&get_env, "XDG_STATE_HOME") {
            return Ok(state_home.join("nuphy-mcp").join("backups"));
        }
        if let Some(data_home) = non_empty_env_path_with(&get_env, "XDG_DATA_HOME") {
            return Ok(data_home.join("nuphy-mcp").join("backups"));
        }
        if let Some(home) = non_empty_env_path_with(&get_env, "HOME") {
            return Ok(home
                .join(".local")
                .join("state")
                .join("nuphy-mcp")
                .join("backups"));
        }
    }

    Err(Error::Backup(
        "cannot determine backup directory: set NUPHY_MCP_BACKUP_DIR or HOME".to_owned(),
    ))
}

fn non_empty_env_path_with<F>(get_env: &F, key: &str) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<std::ffi::OsString>,
{
    let val = get_env(key)?;
    if val.is_empty() {
        None
    } else {
        Some(PathBuf::from(val))
    }
}

/// Atomic filesystem backup store (`index.json` + `entries/<id>.json` + `entries/<id>.bin`).
pub struct BackupStore {
    base_dir: PathBuf,
    write_lock: Mutex<()>,
}

impl BackupStore {
    /// Create a [`BackupStore`] rooted at `base_dir`.
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
            write_lock: Mutex::new(()),
        }
    }

    /// Create a [`BackupStore`] rooted at [`default_backup_dir()`].
    pub fn open_default() -> Result<Self> {
        Ok(Self::new(default_backup_dir()?))
    }

    /// Base directory path of this backup store.
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Atomically persist `raw_bytes` and `snapshot` JSON, returning created [`BackupMetadata`].
    pub fn save(
        &self,
        category: BackupCategory,
        firmware: &FirmwareInfo,
        os_mode: OsMode,
        raw_bytes: &[u8],
        snapshot: serde_json::Value,
        note: Option<String>,
    ) -> Result<BackupMetadata> {
        let unix_secs = current_unix_seconds()?;
        let compact_ts = format_utc_compact(unix_secs);
        let timestamp_utc = format_utc_iso8601(unix_secs);
        let sha256 = sha256_hex(raw_bytes);
        let sha_prefix = sha256.get(..8).unwrap_or(&sha256);
        let seq = BACKUP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let backup_id = format!("{compact_ts}-{}-{pid}-{seq}-{sha_prefix}", category.slug());

        let metadata = BackupMetadata {
            backup_id: backup_id.clone(),
            category,
            firmware_version: firmware.version.clone(),
            os_mode,
            timestamp_utc,
            byte_len: raw_bytes.len(),
            sha256,
            note,
        };

        let entries_dir = self.entries_dir();
        let bin_path = entries_dir.join(format!("{backup_id}.bin"));
        let json_path = entries_dir.join(format!("{backup_id}.json"));

        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::Backup("backup index mutex poisoned".to_owned()))?;
        let _file_lock = self.acquire_index_file_lock()?;
        let mut entries = self.read_index()?;
        entries.insert(0, metadata.clone());
        let index_bytes = serde_json::to_vec_pretty(&entries)
            .map_err(|err| Error::Backup(format!("serialize backup index: {err}")))?;

        write_atomic(&bin_path, raw_bytes)?;
        let envelope = BackupEnvelope {
            metadata: metadata.clone(),
            snapshot,
        };
        let envelope_bytes = match serde_json::to_vec_pretty(&envelope) {
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = fs::remove_file(&bin_path);
                return Err(Error::Backup(format!(
                    "serialize backup {backup_id}: {err}"
                )));
            }
        };
        if let Err(err) = write_atomic(&json_path, &envelope_bytes) {
            let _ = fs::remove_file(&bin_path);
            return Err(err);
        }
        if let Err(err) = write_atomic(&self.index_path(), &index_bytes) {
            let _ = fs::remove_file(&json_path);
            let _ = fs::remove_file(&bin_path);
            return Err(err);
        }

        Ok(metadata)
    }

    /// List backup entries from `index.json` (returns empty vector if no index exists yet).
    pub fn list(&self) -> Result<Vec<BackupMetadata>> {
        self.read_index()
    }

    /// Load and SHA-256-verify a backup entry by `backup_id`.
    pub fn load(&self, backup_id: &str) -> Result<BackupRecord> {
        validate_backup_id(backup_id)?;
        let entries_dir = self.entries_dir();
        let json_path = entries_dir.join(format!("{backup_id}.json"));
        let bin_path = entries_dir.join(format!("{backup_id}.bin"));

        let json_bytes = fs::read(&json_path).map_err(|err| {
            Error::Backup(format!(
                "read backup metadata {}: {err}",
                json_path.display()
            ))
        })?;
        let envelope: BackupEnvelope = serde_json::from_slice(&json_bytes).map_err(|err| {
            Error::Backup(format!(
                "parse backup metadata {}: {err}",
                json_path.display()
            ))
        })?;
        if envelope.metadata.backup_id != backup_id {
            return Err(Error::Backup(format!(
                "backup id mismatch in {}: expected {backup_id}, found {}",
                json_path.display(),
                envelope.metadata.backup_id
            )));
        }

        let raw_bytes = fs::read(&bin_path).map_err(|err| {
            Error::Backup(format!("read backup binary {}: {err}", bin_path.display()))
        })?;
        if raw_bytes.len() != envelope.metadata.byte_len {
            return Err(Error::Backup(format!(
                "backup {backup_id} byte length mismatch: expected {}, got {}",
                envelope.metadata.byte_len,
                raw_bytes.len()
            )));
        }
        let actual_sha = sha256_hex(&raw_bytes);
        if actual_sha != envelope.metadata.sha256 {
            return Err(Error::Backup(format!(
                "backup {backup_id} SHA-256 mismatch: expected {}, got {actual_sha}",
                envelope.metadata.sha256
            )));
        }

        Ok(BackupRecord {
            metadata: envelope.metadata,
            snapshot: envelope.snapshot,
            raw_bytes,
        })
    }

    /// Load and SHA-256-verify a backup, failing closed if firmware version or OS mode differs.
    pub fn load_for_restore(
        &self,
        backup_id: &str,
        current_fw: &FirmwareInfo,
        current_mode: OsMode,
    ) -> Result<BackupRecord> {
        let record = self.load(backup_id)?;
        if record.metadata.firmware_version != current_fw.version {
            return Err(Error::Firmware {
                firmware: current_fw.version.clone(),
                reason: format!(
                    "backup {backup_id} targets firmware {}, refusing cross-firmware restore",
                    record.metadata.firmware_version
                ),
            });
        }
        if record.metadata.os_mode != current_mode {
            return Err(Error::Backup(format!(
                "backup {backup_id} targets OS mode {:?}, current device mode is {:?}",
                record.metadata.os_mode, current_mode
            )));
        }
        Ok(record)
    }

    fn entries_dir(&self) -> PathBuf {
        self.base_dir.join("entries")
    }

    fn index_path(&self) -> PathBuf {
        self.base_dir.join("index.json")
    }

    fn lock_path(&self) -> PathBuf {
        self.base_dir.join("index.lock")
    }

    fn acquire_index_file_lock(&self) -> Result<IndexFileLock> {
        fs::create_dir_all(&self.base_dir).map_err(|err| {
            Error::Backup(format!(
                "create backup directory {}: {err}",
                self.base_dir.display()
            ))
        })?;
        let lock_path = self.lock_path();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| {
                Error::Backup(format!(
                    "open backup index lock {}: {err}",
                    lock_path.display()
                ))
            })?;
        file.lock().map_err(|err| {
            Error::Backup(format!("lock backup index {}: {err}", lock_path.display()))
        })?;
        Ok(IndexFileLock(file))
    }

    fn read_index(&self) -> Result<Vec<BackupMetadata>> {
        let path = self.index_path();
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| {
                Error::Backup(format!("parse backup index {}: {err}", path.display()))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(Error::Backup(format!(
                "read backup index {}: {err}",
                path.display()
            ))),
        }
    }
}

struct IndexFileLock(fs::File);

impl Drop for IndexFileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn validate_backup_id(backup_id: &str) -> Result<()> {
    if backup_id.is_empty() || backup_id.len() > 128 {
        return Err(Error::Backup(format!(
            "invalid backup_id length: {}",
            backup_id.len()
        )));
    }
    if !backup_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(Error::Backup(format!(
            "invalid backup_id '{backup_id}': only ASCII alphanumeric, '-' and '_' are allowed"
        )));
    }
    Ok(())
}

fn write_atomic(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().ok_or_else(|| {
        Error::Backup(format!(
            "backup path {} has no parent directory",
            target.display()
        ))
    })?;
    fs::create_dir_all(parent).map_err(|err| {
        Error::Backup(format!(
            "create backup directory {}: {err}",
            parent.display()
        ))
    })?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::Backup(format!("invalid target path {}", target.display())))?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, target)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(Error::Backup(format!(
            "atomic write to {}: {err}",
            target.display()
        )));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<u64> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| Error::Backup(format!("system clock before UNIX_EPOCH: {err}")))?;
    Ok(duration.as_secs())
}

/// Pure safe Rust FIPS 180-4 SHA-256 hex digest.
pub fn sha256_hex(input: &[u8]) -> String {
    let mut state = SHA256_INIT;
    let mut chunks = input.chunks_exact(64);
    for block in &mut chunks {
        sha256_compress(&mut state, block);
    }

    let rem = chunks.remainder();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut tail = [0u8; 128];
    if let Some(dst) = tail.get_mut(..rem.len()) {
        dst.copy_from_slice(rem);
    }
    if let Some(marker) = tail.get_mut(rem.len()) {
        *marker = 0x80;
    }

    let total_tail_len = if rem.len() + 9 <= 64 { 64 } else { 128 };
    if let Some(len_slot) = tail.get_mut(total_tail_len - 8..total_tail_len) {
        len_slot.copy_from_slice(&bit_len.to_be_bytes());
    }
    if let Some(active_tail) = tail.get(..total_tail_len) {
        for block in active_tail.chunks_exact(64) {
            sha256_compress(&mut state, block);
        }
    }

    let mut hex = String::with_capacity(64);
    for word in &state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

fn sha256_compress(state: &mut [u32; 8], block: &[u8]) {
    let mut schedule = [0u32; 64];
    for (dst, chunk) in schedule.iter_mut().take(16).zip(block.chunks_exact(4)) {
        if let [b0, b1, b2, b3] = *chunk {
            *dst = u32::from_be_bytes([b0, b1, b2, b3]);
        }
    }
    for idx in 16..64 {
        let w15 = schedule.get(idx - 15).copied().unwrap_or(0);
        let w2 = schedule.get(idx - 2).copied().unwrap_or(0);
        let w16 = schedule.get(idx - 16).copied().unwrap_or(0);
        let w7 = schedule.get(idx - 7).copied().unwrap_or(0);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        if let Some(slot) = schedule.get_mut(idx) {
            *slot = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
        }
    }

    let [
        mut va,
        mut vb,
        mut vc,
        mut vd,
        mut ve,
        mut vf,
        mut vg,
        mut vh,
    ] = *state;
    for (&k_const, &word) in SHA256_K.iter().zip(schedule.iter()) {
        let s1 = ve.rotate_right(6) ^ ve.rotate_right(11) ^ ve.rotate_right(25);
        let ch = (ve & vf) ^ ((!ve) & vg);
        let temp1 = vh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(k_const)
            .wrapping_add(word);
        let s0 = va.rotate_right(2) ^ va.rotate_right(13) ^ va.rotate_right(22);
        let maj = (va & vb) ^ (va & vc) ^ (vb & vc);
        let temp2 = s0.wrapping_add(maj);

        vh = vg;
        vg = vf;
        vf = ve;
        ve = vd.wrapping_add(temp1);
        vd = vc;
        vc = vb;
        vb = va;
        va = temp1.wrapping_add(temp2);
    }

    let deltas = [va, vb, vc, vd, ve, vf, vg, vh];
    for (word, delta) in state.iter_mut().zip(deltas) {
        *word = word.wrapping_add(delta);
    }
}

/// Convert UNIX epoch seconds to UTC `(year, month, day, hour, minute, second)`.
const fn unix_to_utc_parts(unix_secs: u64) -> (i64, u64, u64, u64, u64, u64) {
    let days = (unix_secs / 86_400).cast_signed();
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    (
        year,
        month.cast_unsigned(),
        day.cast_unsigned(),
        hour,
        minute,
        second,
    )
}

/// Format UNIX epoch seconds as compact UTC `YYYYMMDDTHHMMSSZ`.
pub fn format_utc_compact(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = unix_to_utc_parts(unix_secs);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// Format UNIX epoch seconds as ISO-8601 UTC `YYYY-MM-DDTHH:MM:SSZ`.
pub fn format_utc_iso8601(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = unix_to_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Result<Self> {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("test_backups")
                .join(format!("{label}-{}-{seq}", std::process::id()));
            fs::create_dir_all(&dir).map_err(|err| {
                Error::Backup(format!("create test dir {}: {err}", dir.display()))
            })?;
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

    #[test]
    fn sha256_matches_nist_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn utc_formatter_matches_known_epoch_and_leap_day() {
        assert_eq!(format_utc_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc_compact(0), "19700101T000000Z");
        assert_eq!(format_utc_iso8601(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(format_utc_compact(1_709_210_096), "20240229T123456Z");
    }

    #[test]
    fn backup_store_save_list_load_and_tamper_detection() -> Result<()> {
        let temp = TempDirGuard::new("roundtrip")?;
        let store = BackupStore::new(temp.path());
        let fw = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let raw = vec![0x01, 0x06, 0x18, 0x04];
        let snapshot = serde_json::json!({ "auto_sleep_enabled": true, "level1_minutes": 6 });

        let meta = store.save(
            BackupCategory::Settings,
            &fw,
            OsMode::Mac,
            &raw,
            snapshot.clone(),
            Some("pre-test".to_owned()),
        )?;

        let list = store.list()?;
        assert_eq!(list.len(), 1);
        assert_eq!(list.first(), Some(&meta));

        let loaded = store.load(&meta.backup_id)?;
        assert_eq!(loaded.raw_bytes, raw);
        assert_eq!(loaded.snapshot, snapshot);
        assert_eq!(loaded.metadata, meta);

        // Tamper .bin file and verify SHA-256 fails closed.
        let bin_path = temp
            .path()
            .join("entries")
            .join(format!("{}.bin", meta.backup_id));
        fs::write(&bin_path, [0x01, 0x07, 0x18, 0x04])
            .map_err(|err| Error::Backup(err.to_string()))?;
        assert!(matches!(store.load(&meta.backup_id), Err(Error::Backup(_))));
        Ok(())
    }

    #[test]
    fn backup_store_rejects_path_traversal_and_cross_mode_or_firmware_restore() -> Result<()> {
        let temp = TempDirGuard::new("guards")?;
        let store = BackupStore::new(temp.path());
        let fw_2007 = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;
        let fw_10146 = FirmwareInfo::parse(&[14, 0, 1, 0xAA, 6, 0])?;

        assert!(matches!(store.load("../evil"), Err(Error::Backup(_))));
        assert!(matches!(store.load("a/b"), Err(Error::Backup(_))));
        assert!(matches!(store.load(""), Err(Error::Backup(_))));

        let meta = store.save(
            BackupCategory::Lighting,
            &fw_2007,
            OsMode::Mac,
            &[0x11; 22],
            serde_json::json!({ "mode": "mac" }),
            None,
        )?;

        store.load_for_restore(&meta.backup_id, &fw_2007, OsMode::Mac)?;

        assert!(matches!(
            store.load_for_restore(&meta.backup_id, &fw_10146, OsMode::Mac),
            Err(Error::Firmware { .. })
        ));
        assert!(matches!(
            store.load_for_restore(&meta.backup_id, &fw_2007, OsMode::Windows),
            Err(Error::Backup(_))
        ));
        Ok(())
    }

    #[test]
    fn concurrent_separate_backup_stores_preserve_all_index_entries() -> Result<()> {
        let temp = TempDirGuard::new("concurrent_stores")?;
        let base_dir = temp.path().to_path_buf();
        let fw = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;

        let ids: Result<Vec<Vec<String>>> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for thread_idx in 0..12u8 {
                let dir = base_dir.clone();
                let fw_ref = &fw;
                handles.push(scope.spawn(move || {
                    let store = BackupStore::new(&dir);
                    let mut saved_ids = Vec::with_capacity(8);
                    for item_idx in 0..8u8 {
                        let raw = [thread_idx, item_idx, 0x18, 0x04];
                        let meta = store.save(
                            BackupCategory::Settings,
                            fw_ref,
                            OsMode::Mac,
                            &raw,
                            serde_json::json!({
                                "thread": thread_idx,
                                "item": item_idx,
                            }),
                            None,
                        )?;
                        assert!(
                            meta.backup_id
                                .contains(&format!("-{}-", std::process::id())),
                            "backup_id {} should include PID",
                            meta.backup_id
                        );
                        saved_ids.push(meta.backup_id);
                    }
                    Ok::<Vec<String>, Error>(saved_ids)
                }));
            }

            let mut all_ids = Vec::with_capacity(12);
            for handle in handles {
                let res = handle
                    .join()
                    .map_err(|_| Error::Backup("backup worker thread panicked".to_owned()))??;
                all_ids.push(res);
            }
            Ok(all_ids)
        });

        let expected_ids: std::collections::BTreeSet<String> = ids?.into_iter().flatten().collect();
        assert_eq!(expected_ids.len(), 96);

        let reader = BackupStore::new(&base_dir);
        let listed = reader.list()?;
        assert_eq!(listed.len(), 96);
        let listed_ids: std::collections::BTreeSet<String> =
            listed.into_iter().map(|entry| entry.backup_id).collect();
        assert_eq!(listed_ids, expected_ids);
        Ok(())
    }

    #[test]
    fn corrupt_index_prevents_orphan_entry_files_and_load_validates_corruption() -> Result<()> {
        let temp = TempDirGuard::new("corruption_edge")?;
        let store = BackupStore::new(temp.path());
        let fw = FirmwareInfo::parse(&[0, 0, 2, 0xAA, 7, 0])?;

        // 1. Corrupt index.json -> list() errors and save() errors without leaving orphan entry files.
        fs::write(temp.path().join("index.json"), "{corrupt-index")
            .map_err(|err| Error::Backup(err.to_string()))?;
        assert!(matches!(store.list(), Err(Error::Backup(_))));
        let save_err = store.save(
            BackupCategory::Settings,
            &fw,
            OsMode::Mac,
            &[1, 6, 24, 4],
            serde_json::json!({}),
            None,
        );
        assert!(matches!(save_err, Err(Error::Backup(_))));
        let entries_dir = temp.path().join("entries");
        if entries_dir.exists() {
            let count = fs::read_dir(&entries_dir)
                .map_err(|err| Error::Backup(err.to_string()))?
                .count();
            assert_eq!(count, 0, "corrupt index save must leave zero orphan files");
        }

        // Reset index.json and save a valid backup for binary/envelope edge tests.
        fs::remove_file(temp.path().join("index.json"))
            .map_err(|err| Error::Backup(err.to_string()))?;
        let meta = store.save(
            BackupCategory::Settings,
            &fw,
            OsMode::Mac,
            &[1, 6, 24, 4],
            serde_json::json!({ "ok": true }),
            None,
        )?;
        let json_path = entries_dir.join(format!("{}.json", meta.backup_id));
        let bin_path = entries_dir.join(format!("{}.bin", meta.backup_id));

        // 2. Truncated .bin (byte_len mismatch)
        fs::write(&bin_path, [1, 6]).map_err(|err| Error::Backup(err.to_string()))?;
        let trunc_err = store.load(&meta.backup_id);
        assert!(
            matches!(trunc_err, Err(Error::Backup(ref msg)) if msg.contains("byte length mismatch")),
            "expected byte length mismatch, got {trunc_err:?}"
        );

        // 3. Missing .bin
        fs::remove_file(&bin_path).map_err(|err| Error::Backup(err.to_string()))?;
        let missing_err = store.load(&meta.backup_id);
        assert!(matches!(missing_err, Err(Error::Backup(_))));

        // 4. backup_id envelope mismatch
        let mut envelope: BackupEnvelope = serde_json::from_slice(
            &fs::read(&json_path).map_err(|err| Error::Backup(err.to_string()))?,
        )
        .map_err(|err| Error::Backup(err.to_string()))?;
        envelope.metadata.backup_id = "other-id".to_owned();
        fs::write(
            &json_path,
            serde_json::to_vec(&envelope).map_err(|err| Error::Backup(err.to_string()))?,
        )
        .map_err(|err| Error::Backup(err.to_string()))?;
        let id_mismatch = store.load(&meta.backup_id);
        assert!(
            matches!(id_mismatch, Err(Error::Backup(ref msg)) if msg.contains("backup id mismatch")),
            "expected backup id mismatch, got {id_mismatch:?}"
        );

        // 5. backup_id length > 128 and invalid characters
        let too_long = "a".repeat(129);
        assert!(matches!(store.load(&too_long), Err(Error::Backup(_))));
        let max_valid_len = "a".repeat(128);
        // Valid characters/length passes validation and hits missing metadata file.
        assert!(
            matches!(store.load(&max_valid_len), Err(Error::Backup(ref msg)) if msg.contains("read backup metadata"))
        );
        assert!(matches!(store.load("bad id"), Err(Error::Backup(_))));
        assert!(matches!(store.load("bad.id"), Err(Error::Backup(_))));
        Ok(())
    }

    #[test]
    fn resolve_backup_dir_env_precedence() -> Result<()> {
        let override_dir = resolve_backup_dir_with(|key| match key {
            "NUPHY_MCP_BACKUP_DIR" => Some(std::ffi::OsString::from("/custom/backups")),
            "HOME" => Some(std::ffi::OsString::from("/Users/alice")),
            _ => None,
        })?;
        assert_eq!(override_dir, PathBuf::from("/custom/backups"));

        // Empty NUPHY_MCP_BACKUP_DIR falls back to HOME/XDG.
        let fallback_dir = resolve_backup_dir_with(|key| match key {
            "NUPHY_MCP_BACKUP_DIR" => Some(std::ffi::OsString::new()),
            "HOME" => Some(std::ffi::OsString::from("/Users/alice")),
            _ => None,
        })?;
        assert!(
            fallback_dir.starts_with("/Users/alice"),
            "unexpected fallback path: {}",
            fallback_dir.display()
        );
        assert!(fallback_dir.ends_with("backups"));

        let missing = resolve_backup_dir_with(|_| None);
        assert!(matches!(missing, Err(Error::Backup(_))));
        Ok(())
    }
}
