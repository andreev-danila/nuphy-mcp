use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use crate::error::{Error, Result};

/// Fixed HID report length for the NuPhy IO S4 protocol.
pub const REPORT_LEN: usize = 64;
/// Header length in bytes (`flag, cmd, key, checksum, len, addr_lo, addr_hi, handle`).
pub const HEADER_LEN: usize = 8;
/// Maximum payload bytes per single S4 frame.
pub const MAX_PAYLOAD_LEN: usize = REPORT_LEN - HEADER_LEN;
/// Maximum RGB payload bytes per chunked `0xD2` (`GetKeyLightColor`) read (`18` LEDs x `3` bytes).
pub const PER_KEY_RGB_CHUNK_LEN: usize = 54;

/// Outgoing host-to-device packet flag.
pub const REQUEST_FLAG: u8 = 0x55;
/// Incoming device-to-host packet flag.
pub const REPLY_FLAG: u8 = 0xAA;

/// Payload byte index carrying the negotiated XOR session key in `0xEE` (`frame[28]`).
pub const SECRET_KEY_INDEX: usize = 20;
/// Fallback session key when `payload[SECRET_KEY_INDEX]` is `0x00`.
pub const SECRET_KEY_FALLBACK: u8 = 0xAA;

/// Forbidden bootloader DFU opcode (never expose, encode, or transmit).
const FORBIDDEN_IAP_CMD: u8 = 0xEF;
/// Forbidden full factory reset opcode (never expose, encode, or transmit).
const FORBIDDEN_FACTORY_RESET_CMD: u8 = 0xF1;

/// Safe NuPhy IO S4 command opcodes (strictly excluding `0xEF` and `0xF1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    /// Read 2.4GHz dongle name (`addr=0, len=20`).
    GetDongelName = 0x2F,
    /// Read active OS mode, layer counts, matrix geometry, and extra key count.
    GetBase = 0xA0,
    /// Read firmware version bytes.
    GetFirmwareInfo = 0xA1,
    /// Read factory default keymap bytes (`8 x 196`B).
    GetDefaultKeys = 0xB1,
    /// Read active user keymap bytes (`8 x 196`B).
    GetUseKeys = 0xB2,
    /// Write active user keymap bytes.
    SetUseKeys = 0xB3,
    /// Restore specified keymap layers to factory defaults.
    RestoreUseLayers = 0xB4,
    /// Read SOCD configuration (`256`B).
    GetSocd = 0xB5,
    /// Write SOCD configuration.
    SetSocd = 0xB6,
    /// Reset SOCD configuration.
    ResetSocd = 0xB7,
    /// Read `TapDance` configuration (`512`B).
    GetTapDance = 0xB8,
    /// Write `TapDance` configuration.
    SetTapDance = 0xB9,
    /// Reset `TapDance` configuration.
    ResetTapDance = 0xBA,
    /// Read TGL configuration (`128`B).
    GetTgl = 0xBB,
    /// Write TGL configuration.
    SetTgl = 0xBC,
    /// Reset TGL configuration.
    ResetTgl = 0xBD,
    /// Toggle live key matrix event upload.
    SetKeyUpload = 0xC1,
    /// Read macro memory region (`2048`B per OS mode).
    GetMacro = 0xC2,
    /// Write macro memory region.
    SetMacro = 0xC3,
    /// Read total addressable LED count (`104` on Air75 V3).
    GetLightCount = 0xD1,
    /// Read per-key RGB color array in `54`-byte aligned chunks.
    GetKeyLightColor = 0xD2,
    /// Read lighting state for a profile handle (`0 = Mac, 1 = Windows`).
    GetLightState = 0xD5,
    /// Write lighting state segment for a profile handle.
    SetLightState = 0xD6,
    /// Write per-key RGB tuples (`[led_idx, R, G, B, ...]`).
    SetSignalColor = 0xD8,
    /// Read keyboard functions (`debounce`, `WinLock`, `Alt+F4`, `Alt+Tab`).
    GetKeyboardFunc = 0xE1,
    /// Write keyboard functions.
    SetKeyboardFunc = 0xE2,
    /// Negotiate volatile XOR session key (`SetSecretKey`).
    SetSecretKey = 0xEE,
    /// Read auto-sleep toggle and level 1/2 sleep timers.
    GetSleepInfo = 0xF3,
    /// Write sleep timer configuration (`4`-byte RMW).
    SetSleepCfg = 0xF5,
    /// Read big-endian `u16` `AppDefine` table size.
    GetAppDefineSize = 0xFA,
    /// Read model-specific `AppDefine` byte(s) (e.g. accessory mode at `addr=168`).
    GetAppDefine = 0xFB,
    /// Write model-specific `AppDefine` byte(s).
    SetAppDefine = 0xFC,
    /// Read firmware debug status.
    GetDebugEnable = 0xFD,
}

impl Command {
    /// Raw protocol command byte.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Decoded S4 protocol reply frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyFrame {
    pub cmd: u8,
    pub key: u8,
    pub len: u8,
    pub addr: u16,
    pub handle: u8,
    pub data: Vec<u8>,
}

/// Single planned read chunk for sequential `56`-byte or `54`-byte S4 transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadChunk {
    pub addr: u16,
    pub len: u8,
}

/// Compute the S4 packet checksum: wrapping sum of bytes `4..64`.
pub fn checksum(frame: &[u8; REPORT_LEN]) -> u8 {
    frame
        .iter()
        .skip(4)
        .fold(0u8, |acc, &byte| acc.wrapping_add(byte))
}

/// Encode a 64-byte NuPhy IO S4 request frame.
///
/// XORs `frame[4..64]` with `session_key` (forced to `0x00` for `0xEE` `SetSecretKey`)
/// and writes `checksum(&frame)` into byte `3`.
pub fn encode_request(
    cmd: u8,
    len: u8,
    addr: u16,
    handle: u8,
    payload: &[u8],
    session_key: u8,
) -> Result<[u8; REPORT_LEN]> {
    if cmd == FORBIDDEN_IAP_CMD || cmd == FORBIDDEN_FACTORY_RESET_CMD {
        return Err(Error::Protocol(format!(
            "command 0x{cmd:02x} is forbidden and cannot be encoded"
        )));
    }
    if usize::from(len) > MAX_PAYLOAD_LEN {
        return Err(Error::Protocol(format!(
            "requested length {len} exceeds maximum payload size {MAX_PAYLOAD_LEN}"
        )));
    }
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(Error::Protocol(format!(
            "payload length {} exceeds maximum payload size {MAX_PAYLOAD_LEN}",
            payload.len()
        )));
    }
    if cmd == Command::SetSecretKey.as_u8() && len != 0 {
        return Err(Error::Protocol(format!(
            "0xEE SetSecretKey request length must be 0, got {len}"
        )));
    }
    if cmd != Command::SetSecretKey.as_u8()
        && !payload.is_empty()
        && payload.len() != usize::from(len)
    {
        return Err(Error::Protocol(format!(
            "payload length {} does not match frame length {len}",
            payload.len()
        )));
    }

    let effective_key = if cmd == Command::SetSecretKey.as_u8() {
        0x00
    } else {
        session_key
    };

    let mut frame = [0u8; REPORT_LEN];
    let [addr_lo, addr_hi] = addr.to_le_bytes();
    {
        let [
            flag_slot,
            cmd_slot,
            key_slot,
            _sum_slot,
            len_slot,
            addr_lo_slot,
            addr_hi_slot,
            handle_slot,
            payload_slots @ ..,
        ] = &mut frame;

        *flag_slot = REQUEST_FLAG;
        *cmd_slot = cmd;
        *key_slot = 0x00;
        *len_slot = len ^ effective_key;
        *addr_lo_slot = addr_lo ^ effective_key;
        *addr_hi_slot = addr_hi ^ effective_key;
        *handle_slot = handle ^ effective_key;

        for (idx, dst) in payload_slots.iter_mut().enumerate() {
            let plain = payload.get(idx).copied().unwrap_or(0);
            *dst = plain ^ effective_key;
        }
    }

    let computed_sum = checksum(&frame);
    if let Some(slot) = frame.get_mut(3) {
        *slot = computed_sum;
    }
    Ok(frame)
}

/// Validate and decode a 64-byte NuPhy IO S4 reply frame.
///
/// Validates `flag == 0xAA`, `cmd == expected_cmd`, and `checksum`, then XOR-decrypts
/// `raw[4..8]` and `raw[8..8 + len]` with `session_key`.
pub fn decode_reply(
    raw: &[u8; REPORT_LEN],
    expected_cmd: u8,
    session_key: u8,
) -> Result<ReplyFrame> {
    let [
        flag,
        cmd,
        key,
        packet_sum,
        raw_len,
        raw_addr_lo,
        raw_addr_hi,
        raw_handle,
        payload @ ..,
    ] = raw;

    if *flag != REPLY_FLAG {
        return Err(Error::Protocol(format!(
            "unexpected reply flag 0x{flag:02x} (expected 0x{REPLY_FLAG:02x})"
        )));
    }
    if *cmd != expected_cmd {
        return Err(Error::Protocol(format!(
            "unexpected reply command 0x{cmd:02x} (expected 0x{expected_cmd:02x})"
        )));
    }

    let expected_sum = checksum(raw);
    if *packet_sum != expected_sum {
        return Err(Error::Protocol(format!(
            "checksum mismatch: packet has 0x{packet_sum:02x}, computed 0x{expected_sum:02x}"
        )));
    }

    let len = *raw_len ^ session_key;
    let payload_len = usize::from(len);
    if payload_len > MAX_PAYLOAD_LEN {
        return Err(Error::Protocol(format!(
            "reply length {len} exceeds maximum payload size {MAX_PAYLOAD_LEN}"
        )));
    }

    let addr = u16::from_le_bytes([*raw_addr_lo ^ session_key, *raw_addr_hi ^ session_key]);
    let handle = *raw_handle ^ session_key;

    let data = payload
        .iter()
        .take(payload_len)
        .map(|&byte| byte ^ session_key)
        .collect();

    Ok(ReplyFrame {
        cmd: *cmd,
        key: *key,
        len,
        addr,
        handle,
        data,
    })
}

/// Generate a 56-byte `0xEE` secret payload seeded from `RandomState`.
///
/// Ensures `payload[20]` is non-zero (`payload[20] || 0xAA`).
pub fn generate_secret_key_payload() -> [u8; MAX_PAYLOAD_LEN] {
    let mut payload = [0u8; MAX_PAYLOAD_LEN];
    for (idx, chunk) in payload.chunks_exact_mut(8).enumerate() {
        let state = RandomState::new();
        let hash = state.hash_one(idx.wrapping_add(1));
        chunk.copy_from_slice(&hash.to_le_bytes());
    }
    let key = derive_session_key(&payload);
    if let Some(slot) = payload.get_mut(SECRET_KEY_INDEX) {
        *slot = key;
    }
    payload
}

/// Derive the active S4 session key from a 56-byte `0xEE` payload (`payload[20] || 0xAA`).
pub const fn derive_session_key(payload: &[u8; MAX_PAYLOAD_LEN]) -> u8 {
    let candidate = payload[SECRET_KEY_INDEX];
    if candidate == 0 {
        SECRET_KEY_FALLBACK
    } else {
        candidate
    }
}

/// Build an unencrypted `0xEE` (`SetSecretKey`) request frame and return `(frame, session_key)`.
pub fn build_secret_key_request(
    secret_payload: &[u8; MAX_PAYLOAD_LEN],
) -> Result<([u8; REPORT_LEN], u8)> {
    let key = derive_session_key(secret_payload);
    let mut payload = *secret_payload;
    if let Some(slot) = payload.get_mut(SECRET_KEY_INDEX) {
        *slot = key;
    }
    let frame = encode_request(Command::SetSecretKey.as_u8(), 0, 0, 0, &payload, 0x00)?;
    Ok((frame, key))
}

/// Verify a `0xEE` (`SetSecretKey`) hardware reply against the transmitted payload and key.
///
/// Checks `rep[0] == 0xAA`, `rep[1] == 0xEE`, `rep[3] == checksum(rep)`,
/// `rep[4..8] == [expected_key; 4]`, and `rep[8..64] == payload ^ expected_key`.
pub fn verify_secret_key_reply(
    raw: &[u8; REPORT_LEN],
    secret_payload: &[u8; MAX_PAYLOAD_LEN],
    expected_key: u8,
) -> Result<()> {
    let [flag, cmd, _key, packet_sum, hdr @ ..] = raw;
    if *flag != REPLY_FLAG {
        return Err(Error::Protocol(format!(
            "unexpected 0xEE reply flag 0x{flag:02x} (expected 0x{REPLY_FLAG:02x})"
        )));
    }
    if *cmd != Command::SetSecretKey.as_u8() {
        return Err(Error::Protocol(format!(
            "unexpected 0xEE reply command 0x{cmd:02x}"
        )));
    }
    let expected_sum = checksum(raw);
    if *packet_sum != expected_sum {
        return Err(Error::Protocol(format!(
            "0xEE checksum mismatch: packet has 0x{packet_sum:02x}, computed 0x{expected_sum:02x}"
        )));
    }

    let Some(header_echo) = hdr.get(..4) else {
        return Err(Error::Protocol("0xEE reply missing header echo".to_owned()));
    };
    if header_echo != [expected_key; 4] {
        return Err(Error::Protocol(format!(
            "0xEE header echo mismatch: got {header_echo:02x?}, expected [{expected_key:02x}; 4]"
        )));
    }

    let Some(body) = hdr.get(4..) else {
        return Err(Error::Protocol(
            "0xEE reply missing payload echo".to_owned(),
        ));
    };
    for (idx, (&actual, &orig)) in body.iter().zip(secret_payload.iter()).enumerate() {
        let plain = if idx == SECRET_KEY_INDEX {
            expected_key
        } else {
            orig
        };
        let expected_byte = plain ^ expected_key;
        if actual != expected_byte {
            return Err(Error::Protocol(format!(
                "0xEE payload echo mismatch at payload[{idx}]: got 0x{actual:02x}, expected 0x{expected_byte:02x}"
            )));
        }
    }

    Ok(())
}

/// Plan sequential S4 read chunks starting at `base_addr` with at most `max_chunk` bytes each.
pub fn plan_read_chunks(
    base_addr: u16,
    total_len: usize,
    max_chunk: usize,
) -> Result<Vec<ReadChunk>> {
    validate_chunk_size(max_chunk)?;
    validate_addr_range(base_addr, total_len)?;
    let mut chunks = Vec::new();
    let mut addr = base_addr;
    let mut remaining = total_len;

    while remaining > 0 {
        let chunk_len = remaining.min(max_chunk);
        let len_u8 = u8::try_from(chunk_len)
            .map_err(|_| Error::Validation(format!("chunk length {chunk_len} exceeds u8::MAX")))?;
        chunks.push(ReadChunk { addr, len: len_u8 });
        remaining -= chunk_len;
        if remaining > 0 {
            let step = u16::try_from(chunk_len)
                .map_err(|_| Error::Validation(format!("chunk step {chunk_len} exceeds u16")))?;
            addr = addr.checked_add(step).ok_or_else(|| {
                Error::Validation(format!(
                    "read address overflow at base_addr={base_addr}, total_len={total_len}"
                ))
            })?;
        }
    }

    Ok(chunks)
}

/// Plan sequential S4 write chunks starting at `base_addr` with at most `max_chunk` bytes each.
pub fn plan_write_chunks(
    base_addr: u16,
    data: &[u8],
    max_chunk: usize,
) -> Result<Vec<(u16, &[u8])>> {
    validate_chunk_size(max_chunk)?;
    validate_addr_range(base_addr, data.len())?;
    let mut chunks = Vec::new();
    let mut addr = base_addr;
    let total_chunks = data.len().div_ceil(max_chunk);

    for (idx, slice) in data.chunks(max_chunk).enumerate() {
        chunks.push((addr, slice));
        if idx + 1 < total_chunks {
            let step = u16::try_from(slice.len()).map_err(|_| {
                Error::Validation(format!("chunk step {} exceeds u16", slice.len()))
            })?;
            addr = addr.checked_add(step).ok_or_else(|| {
                Error::Validation(format!(
                    "write address overflow at base_addr={base_addr}, total_len={}",
                    data.len()
                ))
            })?;
        }
    }

    Ok(chunks)
}

fn validate_chunk_size(max_chunk: usize) -> Result<()> {
    if max_chunk == 0 || max_chunk > MAX_PAYLOAD_LEN {
        return Err(Error::Validation(format!(
            "max_chunk {max_chunk} must be within 1..={MAX_PAYLOAD_LEN}"
        )));
    }
    Ok(())
}

fn validate_addr_range(base_addr: u16, total_len: usize) -> Result<()> {
    if total_len == 0 {
        return Ok(());
    }
    let last_offset = u16::try_from(total_len - 1).map_err(|_| {
        Error::Validation(format!(
            "transfer length {total_len} exceeds 16-bit address space"
        ))
    })?;
    let _ = base_addr.checked_add(last_offset).ok_or_else(|| {
        Error::Validation(format!(
            "address range overflow: base_addr={base_addr}, total_len={total_len}"
        ))
    })?;
    Ok(())
}

/// Format bytes as lowercase space-separated hexadecimal pairs.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_roundtrip_with_xor_session_key() -> Result<()> {
        let payload = [0x01, 0x02, 0xAB, 0xCD];
        let key = 0x5A;
        let mut frame = encode_request(0xA0, 4, 0x0123, 0x01, &payload, key)?;
        assert_eq!(frame.first().copied(), Some(REQUEST_FLAG));
        assert_eq!(frame.get(3).copied(), Some(checksum(&frame)));
        // Bytes 4..64 are all XORed with `key`, including zero-padded tail bytes.
        assert_eq!(frame.get(63).copied(), Some(key));

        if let Some(flag) = frame.get_mut(0) {
            *flag = REPLY_FLAG;
        }
        let decoded = decode_reply(&frame, 0xA0, key)?;
        assert_eq!(decoded.cmd, 0xA0);
        assert_eq!(decoded.key, 0x00);
        assert_eq!(decoded.len, 4);
        assert_eq!(decoded.addr, 0x0123);
        assert_eq!(decoded.handle, 0x01);
        assert_eq!(decoded.data, payload);
        Ok(())
    }

    #[test]
    fn decode_rejects_bad_flag_wrong_cmd_bad_checksum_and_len_overflow() -> Result<()> {
        let base = encode_request(0xA1, 8, 0, 0, &[], 0)?;

        let bad_flag = base;
        assert!(decode_reply(&bad_flag, 0xA1, 0).is_err());

        let mut wrong_cmd = base;
        if let Some(flag) = wrong_cmd.get_mut(0) {
            *flag = REPLY_FLAG;
        }
        assert!(decode_reply(&wrong_cmd, 0xA0, 0).is_err());

        let mut bad_sum = wrong_cmd;
        if let Some(byte) = bad_sum.get_mut(10) {
            *byte ^= 0xFF;
        }
        assert!(decode_reply(&bad_sum, 0xA1, 0).is_err());

        let mut bad_len = wrong_cmd;
        if let Some(len_slot) = bad_len.get_mut(4) {
            *len_slot = 57;
        }
        let sum = checksum(&bad_len);
        if let Some(sum_slot) = bad_len.get_mut(3) {
            *sum_slot = sum;
        }
        assert!(decode_reply(&bad_len, 0xA1, 0).is_err());
        Ok(())
    }

    #[test]
    fn secret_key_handshake_stays_plaintext_and_verifies_reply() -> Result<()> {
        let mut payload = [0x22u8; MAX_PAYLOAD_LEN];
        if let Some(slot) = payload.get_mut(SECRET_KEY_INDEX) {
            *slot = 0x00;
        }
        assert_eq!(derive_session_key(&payload), SECRET_KEY_FALLBACK);

        let (req, key) = build_secret_key_request(&payload)?;
        assert_eq!(key, SECRET_KEY_FALLBACK);
        assert_eq!(req.get(4..8), Some([0u8; 4].as_slice()));
        assert_eq!(req.get(28).copied(), Some(SECRET_KEY_FALLBACK));

        let mut rep = [0u8; REPORT_LEN];
        if let Some(head) = rep.get_mut(..4) {
            head.copy_from_slice(&[REPLY_FLAG, Command::SetSecretKey.as_u8(), 0x00, 0x00]);
        }
        if let Some(echo_hdr) = rep.get_mut(4..8) {
            echo_hdr.copy_from_slice(&[key; 4]);
        }
        if let (Some(rep_body), Some(req_body)) = (rep.get_mut(8..), req.get(8..)) {
            for (dst, &src) in rep_body.iter_mut().zip(req_body.iter()) {
                *dst = src ^ key;
            }
        }
        let sum = checksum(&rep);
        if let Some(slot) = rep.get_mut(3) {
            *slot = sum;
        }

        verify_secret_key_reply(&rep, &payload, key)?;

        let mut non_zero_payload = [0x11u8; MAX_PAYLOAD_LEN];
        if let Some(slot) = non_zero_payload.get_mut(SECRET_KEY_INDEX) {
            *slot = 0x5A;
        }
        assert_eq!(derive_session_key(&non_zero_payload), 0x5A);
        Ok(())
    }

    #[test]
    fn forbidden_opcodes_are_rejected_by_encoder() {
        assert!(encode_request(0xEF, 0, 0, 0, &[], 0).is_err());
        assert!(encode_request(0xF1, 0, 0, 0, &[], 0).is_err());
    }

    #[test]
    fn encode_request_rejects_mismatched_non_empty_payload_length() {
        assert!(matches!(
            encode_request(0xF5, 2, 0, 0, &[1, 2, 3, 4], 0),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            encode_request(0xF5, 8, 0, 0, &[1, 2], 0),
            Err(Error::Protocol(_))
        ));
        assert!(encode_request(0xF5, 4, 0, 0, &[1, 2, 3, 4], 0x5A).is_ok());
        assert!(encode_request(0xA1, 8, 0, 0, &[], 0x5A).is_ok());
    }

    #[test]
    fn chunk_planners_handle_56_and_54_byte_sizes_and_overflow() -> Result<()> {
        assert!(plan_read_chunks(0, 0, MAX_PAYLOAD_LEN)?.is_empty());

        let chunks_56 = plan_read_chunks(0, 56, MAX_PAYLOAD_LEN)?;
        assert_eq!(chunks_56, vec![ReadChunk { addr: 0, len: 56 }]);

        let chunks_57 = plan_read_chunks(0, 57, MAX_PAYLOAD_LEN)?;
        assert_eq!(
            chunks_57,
            vec![
                ReadChunk { addr: 0, len: 56 },
                ReadChunk { addr: 56, len: 1 }
            ]
        );

        let chunks_196 = plan_read_chunks(196, 196, MAX_PAYLOAD_LEN)?;
        assert_eq!(
            chunks_196,
            vec![
                ReadChunk { addr: 196, len: 56 },
                ReadChunk { addr: 252, len: 56 },
                ReadChunk { addr: 308, len: 56 },
                ReadChunk { addr: 364, len: 28 },
            ]
        );

        let rgb_chunks = plan_read_chunks(0, 312, PER_KEY_RGB_CHUNK_LEN)?;
        assert_eq!(
            rgb_chunks,
            vec![
                ReadChunk { addr: 0, len: 54 },
                ReadChunk { addr: 54, len: 54 },
                ReadChunk { addr: 108, len: 54 },
                ReadChunk { addr: 162, len: 54 },
                ReadChunk { addr: 216, len: 54 },
                ReadChunk { addr: 270, len: 42 },
            ]
        );

        let write_data = vec![0xAAu8; 2048];
        let write_chunks = plan_write_chunks(2048, &write_data, MAX_PAYLOAD_LEN)?;
        assert_eq!(write_chunks.len(), 37);
        assert_eq!(
            write_chunks.first().map(|(a, c)| (*a, c.len())),
            Some((2048, 56))
        );
        assert_eq!(
            write_chunks.last().map(|(a, c)| (*a, c.len())),
            Some((4064, 32))
        );

        assert!(plan_read_chunks(u16::MAX, 1, MAX_PAYLOAD_LEN).is_ok());
        assert!(plan_read_chunks(u16::MAX, 2, MAX_PAYLOAD_LEN).is_err());
        assert!(plan_write_chunks(u16::MAX, &[0u8; 2], MAX_PAYLOAD_LEN).is_err());
        assert!(plan_write_chunks(u16::MAX - 10, &[0u8; 20], MAX_PAYLOAD_LEN).is_err());
        Ok(())
    }

    #[test]
    fn verify_secret_key_reply_rejects_all_5_error_branches() -> Result<()> {
        let mut payload = [0x33u8; MAX_PAYLOAD_LEN];
        if let Some(slot) = payload.get_mut(SECRET_KEY_INDEX) {
            *slot = 0x5A;
        }
        let (req, key) = build_secret_key_request(&payload)?;

        let mut valid = [0u8; REPORT_LEN];
        if let Some(head) = valid.get_mut(..4) {
            head.copy_from_slice(&[REPLY_FLAG, Command::SetSecretKey.as_u8(), 0x00, 0x00]);
        }
        if let Some(hdr) = valid.get_mut(4..8) {
            hdr.copy_from_slice(&[key; 4]);
        }
        if let (Some(dst), Some(src)) = (valid.get_mut(8..), req.get(8..)) {
            for (d, &s) in dst.iter_mut().zip(src.iter()) {
                *d = s ^ key;
            }
        }
        let valid_sum = checksum(&valid);
        if let Some(slot) = valid.get_mut(3) {
            *slot = valid_sum;
        }
        verify_secret_key_reply(&valid, &payload, key)?;

        // 1. Wrong flag
        let mut bad_flag = valid;
        if let Some(slot) = bad_flag.get_mut(0) {
            *slot = REQUEST_FLAG;
        }
        assert!(matches!(
            verify_secret_key_reply(&bad_flag, &payload, key),
            Err(Error::Protocol(ref msg)) if msg.contains("reply flag")
        ));

        // 2. Wrong cmd
        let mut bad_cmd = valid;
        if let Some(slot) = bad_cmd.get_mut(1) {
            *slot = Command::GetFirmwareInfo.as_u8();
        }
        assert!(matches!(
            verify_secret_key_reply(&bad_cmd, &payload, key),
            Err(Error::Protocol(ref msg)) if msg.contains("reply command")
        ));

        // 3. Bad checksum
        let mut bad_sum = valid;
        if let Some(slot) = bad_sum.get_mut(3) {
            *slot = valid_sum.wrapping_add(1);
        }
        assert!(matches!(
            verify_secret_key_reply(&bad_sum, &payload, key),
            Err(Error::Protocol(ref msg)) if msg.contains("checksum mismatch")
        ));

        // 4. Header echo mismatch (valid checksum)
        let mut bad_hdr = valid;
        if let Some(slot) = bad_hdr.get_mut(5) {
            *slot ^= 0x01;
        }
        let hdr_sum = checksum(&bad_hdr);
        if let Some(slot) = bad_hdr.get_mut(3) {
            *slot = hdr_sum;
        }
        assert!(matches!(
            verify_secret_key_reply(&bad_hdr, &payload, key),
            Err(Error::Protocol(ref msg)) if msg.contains("header echo mismatch")
        ));

        // 5. Payload echo mismatch (valid checksum)
        let mut bad_body = valid;
        if let Some(slot) = bad_body.get_mut(8) {
            *slot ^= 0x01;
        }
        let body_sum = checksum(&bad_body);
        if let Some(slot) = bad_body.get_mut(3) {
            *slot = body_sum;
        }
        assert!(matches!(
            verify_secret_key_reply(&bad_body, &payload, key),
            Err(Error::Protocol(ref msg)) if msg.contains("payload echo mismatch")
        ));
        Ok(())
    }

    #[test]
    fn encode_request_and_chunk_size_validate_bounds_and_0xee_len() {
        // len > 56
        assert!(matches!(
            encode_request(0xA0, 57, 0, 0, &[], 0),
            Err(Error::Protocol(ref msg)) if msg.contains("exceeds maximum payload size")
        ));
        // payload.len() > 56
        assert!(matches!(
            encode_request(0xB3, 56, 0, 0, &[0u8; 57], 0),
            Err(Error::Protocol(ref msg)) if msg.contains("exceeds maximum payload size")
        ));
        // cmd == 0xEE with non-zero len
        assert!(matches!(
            encode_request(Command::SetSecretKey.as_u8(), 1, 0, 0, &[0u8; 56], 0),
            Err(Error::Protocol(ref msg)) if msg.contains("0xEE")
        ));
        // validate_chunk_size(0) and validate_chunk_size(57)
        assert!(matches!(
            validate_chunk_size(0),
            Err(Error::Validation(ref msg)) if msg.contains("max_chunk")
        ));
        assert!(matches!(
            validate_chunk_size(57),
            Err(Error::Validation(ref msg)) if msg.contains("max_chunk")
        ));
        assert!(matches!(
            plan_read_chunks(0, 10, 0),
            Err(Error::Validation(_))
        ));
        assert!(matches!(
            plan_write_chunks(0, &[1, 2], 57),
            Err(Error::Validation(_))
        ));
    }
}
