use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::hid::Transport;
use crate::protocol::{
    BaseInfo, Command, DeviceCapabilities, FirmwareInfo, MAX_PAYLOAD_LEN, ReplyFrame,
    build_secret_key_request, decode_reply, encode_request, generate_secret_key_payload,
    plan_read_chunks, plan_write_chunks, verify_secret_key_reply,
};

/// Verified device identity and fail-closed capabilities cached by [`HidSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceSessionInfo {
    pub firmware: FirmwareInfo,
    pub base: BaseInfo,
    pub capabilities: DeviceCapabilities,
}

struct SessionInner {
    transport: Box<dyn Transport>,
    session_key: Option<u8>,
    firmware: Option<FirmwareInfo>,
    base: Option<BaseInfo>,
    capabilities: Option<DeviceCapabilities>,
}

/// Thread-safe, single-writer NuPhy IO S4 HID session manager.
#[derive(Clone)]
pub struct HidSession {
    inner: Arc<Mutex<SessionInner>>,
    rmw_lock: Arc<Mutex<()>>,
}

impl HidSession {
    /// Wrap a boxed [`Transport`] inside a single-writer [`HidSession`].
    pub fn new(transport: Box<dyn Transport>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SessionInner {
                transport,
                session_key: None,
                firmware: None,
                base: None,
                capabilities: None,
            })),
            rmw_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Wrap any concrete [`Transport`] inside a single-writer [`HidSession`].
    pub fn from_transport<T: Transport + 'static>(transport: T) -> Self {
        Self::new(Box::new(transport))
    }

    fn lock(&self) -> Result<MutexGuard<'_, SessionInner>> {
        self.inner
            .lock()
            .map_err(|_| Error::Protocol("HID session mutex poisoned".to_owned()))
    }

    /// Acquire the outer read-modify-write lock so an entire multi-step mutation
    /// executes atomically without interleaving across concurrent callers.
    ///
    /// Low-level [`HidSession`] I/O methods never acquire this lock, avoiding lock-order inversions.
    pub fn with_rmw_lock<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let _guard = self
            .rmw_lock
            .lock()
            .map_err(|_| Error::Protocol("HID RMW mutex poisoned".to_owned()))?;
        f()
    }

    /// Return the currently negotiated volatile XOR session key, if any.
    pub fn session_key(&self) -> Result<Option<u8>> {
        let guard = self.lock()?;
        Ok(guard.session_key)
    }

    /// Execute a single read-only S4 frame with lazy `0xEE` handshake, key-invalidation
    /// retry, and reconnect + `0xA1`/`0xA0` refresh on reconnectable transport errors.
    pub fn read_frame(&self, cmd: Command, len: u8, addr: u16, handle: u8) -> Result<ReplyFrame> {
        let mut guard = self.lock()?;
        Self::read_frame_locked(&mut guard, cmd, len, addr, handle)
    }

    /// Execute a single mutating S4 frame. Never blindly retries after the write frame is sent.
    pub fn write_frame(
        &self,
        cmd: Command,
        addr: u16,
        handle: u8,
        payload: &[u8],
    ) -> Result<ReplyFrame> {
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(Error::Validation(format!(
                "write payload length {} exceeds maximum {MAX_PAYLOAD_LEN}",
                payload.len()
            )));
        }
        let mut guard = self.lock()?;
        Self::write_frame_locked(&mut guard, cmd, addr, handle, payload)
    }

    /// Read `total_len` bytes sequentially in chunks of at most `max_chunk` bytes.
    pub fn read_chunked(
        &self,
        cmd: Command,
        base_addr: u16,
        total_len: usize,
        handle: u8,
        max_chunk: usize,
    ) -> Result<Vec<u8>> {
        let chunks = plan_read_chunks(base_addr, total_len, max_chunk)?;
        let mut guard = self.lock()?;
        let mut out = Vec::with_capacity(total_len);
        for chunk in chunks {
            let reply = Self::read_frame_locked(&mut guard, cmd, chunk.len, chunk.addr, handle)?;
            let expected = usize::from(chunk.len);
            if reply.data.len() != expected {
                return Err(Error::Protocol(format!(
                    "chunked read 0x{:02x} at addr {} returned {} bytes (expected {expected})",
                    cmd.as_u8(),
                    chunk.addr,
                    reply.data.len()
                )));
            }
            out.extend_from_slice(&reply.data);
        }
        drop(guard);
        Ok(out)
    }

    /// Write `data` sequentially in chunks of at most `max_chunk` bytes, failing closed on error.
    pub fn write_chunked(
        &self,
        cmd: Command,
        base_addr: u16,
        handle: u8,
        data: &[u8],
        max_chunk: usize,
    ) -> Result<()> {
        let chunks = plan_write_chunks(base_addr, data, max_chunk)?;
        let mut guard = self.lock()?;
        for (addr, slice) in chunks {
            let _ = Self::write_frame_locked(&mut guard, cmd, addr, handle, slice)?;
        }
        drop(guard);
        Ok(())
    }

    /// Write multiple `<= MAX_PAYLOAD_LEN` payloads sequentially at a fixed `addr` and `handle`
    /// under a single session lock hold, failing closed on the first error.
    pub fn write_frames_fixed_addr(
        &self,
        cmd: Command,
        addr: u16,
        handle: u8,
        payloads: &[&[u8]],
    ) -> Result<()> {
        for (idx, payload) in payloads.iter().enumerate() {
            if payload.len() > MAX_PAYLOAD_LEN {
                return Err(Error::Validation(format!(
                    "write frame {idx} payload length {} exceeds maximum {MAX_PAYLOAD_LEN}",
                    payload.len()
                )));
            }
        }
        if payloads.is_empty() {
            return Ok(());
        }
        let mut guard = self.lock()?;
        for payload in payloads {
            let _ = Self::write_frame_locked(&mut guard, cmd, addr, handle, payload)?;
        }
        drop(guard);
        Ok(())
    }

    /// Re-read `0xA1` + `0xA0` from hardware and validate [`DeviceCapabilities`] fail-closed.
    pub fn refresh_device_info(&self) -> Result<DeviceSessionInfo> {
        let mut guard = self.lock()?;
        Self::refresh_device_info_locked(&mut guard)
    }

    /// Return cached device info and capabilities, refreshing from hardware if needed.
    pub fn device_info(&self) -> Result<DeviceSessionInfo> {
        let mut guard = self.lock()?;
        if let (Some(firmware), Some(base), Some(capabilities)) = (
            guard.firmware.clone(),
            guard.base.clone(),
            guard.capabilities,
        ) {
            drop(guard);
            return Ok(DeviceSessionInfo {
                firmware,
                base,
                capabilities,
            });
        }
        Self::refresh_device_info_locked(&mut guard)
    }

    /// Return verified fail-closed capabilities, refreshing device info if not cached.
    pub fn capabilities(&self) -> Result<DeviceCapabilities> {
        Ok(self.device_info()?.capabilities)
    }

    fn clear_cached_device_info(inner: &mut SessionInner) {
        inner.firmware = None;
        inner.base = None;
        inner.capabilities = None;
    }

    fn ensure_session_key_locked(inner: &mut SessionInner) -> Result<u8> {
        if let Some(key) = inner.session_key {
            return Ok(key);
        }
        let payload = generate_secret_key_payload();
        let (req, key) = build_secret_key_request(&payload)?;
        let raw = inner
            .transport
            .exchange(&req, Command::SetSecretKey.as_u8())?;
        verify_secret_key_reply(&raw, &payload, key)?;
        inner.session_key = Some(key);
        Ok(key)
    }

    fn ensure_session_key_with_reconnect_locked(inner: &mut SessionInner) -> Result<u8> {
        match Self::ensure_session_key_locked(inner) {
            Ok(key) => Ok(key),
            Err(err) if err.is_reconnectable() => {
                inner.session_key = None;
                Self::clear_cached_device_info(inner);
                inner.transport.reconnect()?;
                Self::ensure_session_key_locked(inner)
            }
            Err(err) => Err(err),
        }
    }

    fn exchange_read_once_locked(
        inner: &mut SessionInner,
        cmd: Command,
        len: u8,
        addr: u16,
        handle: u8,
    ) -> Result<ReplyFrame> {
        let key = Self::ensure_session_key_locked(inner)?;
        let req = encode_request(cmd.as_u8(), len, addr, handle, &[], key)?;
        let raw = inner.transport.exchange(&req, cmd.as_u8())?;
        decode_reply(&raw, cmd.as_u8(), key)
    }

    fn read_without_reconnect_locked(
        inner: &mut SessionInner,
        cmd: Command,
        len: u8,
        addr: u16,
        handle: u8,
    ) -> Result<ReplyFrame> {
        match Self::exchange_read_once_locked(inner, cmd, len, addr, handle) {
            Ok(reply) => Ok(reply),
            Err(Error::Protocol(_)) => {
                inner.session_key = None;
                let retry = Self::exchange_read_once_locked(inner, cmd, len, addr, handle);
                if retry.is_err() {
                    inner.session_key = None;
                }
                retry
            }
            Err(err) => {
                inner.session_key = None;
                Err(err)
            }
        }
    }

    fn read_frame_locked(
        inner: &mut SessionInner,
        cmd: Command,
        len: u8,
        addr: u16,
        handle: u8,
    ) -> Result<ReplyFrame> {
        if inner.session_key.is_none() {
            let _ = Self::ensure_session_key_with_reconnect_locked(inner)?;
        }

        match Self::read_without_reconnect_locked(inner, cmd, len, addr, handle) {
            Ok(reply) => Ok(reply),
            Err(err) if err.is_reconnectable() => {
                inner.session_key = None;
                Self::clear_cached_device_info(inner);
                inner.transport.reconnect()?;
                let _ = Self::ensure_session_key_locked(inner)?;
                if let Err(refresh_err) = Self::refresh_device_info_locked(inner) {
                    inner.session_key = None;
                    return Err(refresh_err);
                }
                Self::read_without_reconnect_locked(inner, cmd, len, addr, handle)
            }
            Err(err) => {
                inner.session_key = None;
                Err(err)
            }
        }
    }

    fn write_frame_locked(
        inner: &mut SessionInner,
        cmd: Command,
        addr: u16,
        handle: u8,
        payload: &[u8],
    ) -> Result<ReplyFrame> {
        let len = u8::try_from(payload.len())
            .map_err(|_| Error::Validation("write payload length exceeds u8".to_owned()))?;
        let key = Self::ensure_session_key_with_reconnect_locked(inner)?;
        let req = encode_request(cmd.as_u8(), len, addr, handle, payload, key)?;
        // Never blindly retry once a mutating frame has been sent to the device.
        let result = inner
            .transport
            .exchange(&req, cmd.as_u8())
            .and_then(|raw| decode_reply(&raw, cmd.as_u8(), key));
        if let Err(err) = result {
            inner.session_key = None;
            if err.is_reconnectable() {
                Self::clear_cached_device_info(inner);
            }
            return Err(err);
        }
        result
    }

    fn read_device_info_once_locked(inner: &mut SessionInner) -> Result<DeviceSessionInfo> {
        let fw_reply =
            Self::read_without_reconnect_locked(inner, Command::GetFirmwareInfo, 8, 0, 0)?;
        let firmware = FirmwareInfo::parse(&fw_reply.data)?;

        let base_reply = Self::read_without_reconnect_locked(inner, Command::GetBase, 8, 0, 0)?;
        let base = BaseInfo::parse(&base_reply.data)?;

        let capabilities = DeviceCapabilities::for_firmware(&firmware)?;

        inner.firmware = Some(firmware.clone());
        inner.base = Some(base.clone());
        inner.capabilities = Some(capabilities);

        Ok(DeviceSessionInfo {
            firmware,
            base,
            capabilities,
        })
    }

    fn refresh_device_info_locked(inner: &mut SessionInner) -> Result<DeviceSessionInfo> {
        Self::clear_cached_device_info(inner);
        if inner.session_key.is_none() {
            let _ = Self::ensure_session_key_with_reconnect_locked(inner)?;
        }

        let result = match Self::read_device_info_once_locked(inner) {
            Ok(info) => Ok(info),
            Err(err) if err.is_reconnectable() => {
                inner.session_key = None;
                Self::clear_cached_device_info(inner);
                inner.transport.reconnect()?;
                let _ = Self::ensure_session_key_locked(inner)?;
                Self::read_device_info_once_locked(inner)
            }
            Err(err) => Err(err),
        };
        if result.is_err() {
            inner.session_key = None;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use super::*;
    use crate::hid::mock::{MockFault, MockTransport};
    use crate::protocol::MAX_PAYLOAD_LEN;

    struct SharedMockTransport(Arc<Mutex<MockTransport>>);

    impl Transport for SharedMockTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.exchange(request, expected_cmd)
        }

        fn reconnect(&mut self) -> Result<()> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.reconnect()
        }
    }

    #[test]
    fn lazy_handshake_runs_once_across_multiple_reads() -> Result<()> {
        let mock = Arc::new(Mutex::new(
            MockTransport::fw_2_0_0_7().with_initial_session_key(0x11),
        ));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));

        let info = session.refresh_device_info()?;
        assert_eq!(info.firmware.version, "2.0.0.7");
        assert_eq!(info.capabilities.light_state_len, 22);
        let _ = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let commands = guard.tx_commands().to_vec();
        drop(guard);
        assert_eq!(
            commands,
            &[
                Command::SetSecretKey.as_u8(),
                Command::GetFirmwareInfo.as_u8(),
                Command::GetBase.as_u8(),
                Command::GetSleepInfo.as_u8(),
            ]
        );
        Ok(())
    }

    #[test]
    fn key_invalidation_triggers_single_renegotiation_and_succeeds() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));

        let _ = session.refresh_device_info()?;
        let initial_key = session.session_key()?;
        assert!(initial_key.is_some());

        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::KeyInvalidated(0x22));
        }

        let sleep = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
        assert_eq!(sleep.data, vec![0x01, 0x06, 0x18, 0x04]);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let active_key = guard.active_session_key();
        let ee_count = count_opcode(guard.tx_commands(), Command::SetSecretKey.as_u8());
        drop(guard);
        assert_ne!(active_key, 0x22);
        assert_eq!(ee_count, 2);
        Ok(())
    }

    #[test]
    fn disconnect_on_read_reconnects_renegotiates_and_refreshes_device_info() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));

        let _ = session.refresh_device_info()?;
        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::Disconnected);
        }

        let sleep = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
        assert_eq!(sleep.data, vec![0x01, 0x06, 0x18, 0x04]);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let reconnects = guard.reconnect_count();
        let fw_count = count_opcode(guard.tx_commands(), Command::GetFirmwareInfo.as_u8());
        drop(guard);
        assert_eq!(reconnects, 1);
        assert_eq!(fw_count, 2);
        Ok(())
    }

    #[test]
    fn write_frame_never_blindly_retries_after_transport_error() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let _ = session.refresh_device_info()?;

        let tx_before = {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::Timeout);
            guard.tx_count()
        };

        let res = session.write_frame(Command::SetSleepCfg, 0, 0, &[1, 7, 24, 4]);
        assert!(matches!(res, Err(Error::Timeout { .. })));

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let tx_after = guard.tx_count();
        let reconnects = guard.reconnect_count();
        drop(guard);
        assert_eq!(tx_after, tx_before);
        assert_eq!(reconnects, 0);
        Ok(())
    }

    fn count_opcode(opcodes: &[u8], target: u8) -> usize {
        opcodes
            .iter()
            .fold(0usize, |acc, &cmd| acc + usize::from(cmd == target))
    }

    #[test]
    fn chunked_rw_succeeds_and_fails_closed_on_chunk_error() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let _ = session.refresh_device_info()?;

        let payload: Vec<u8> = (0..196u16)
            .map(|i| u8::try_from(i % 251).unwrap_or(0))
            .collect();
        session.write_chunked(Command::SetUseKeys, 196, 0, &payload, MAX_PAYLOAD_LEN)?;
        let read_back = session.read_chunked(Command::GetUseKeys, 196, 196, 0, MAX_PAYLOAD_LEN)?;
        assert_eq!(read_back, payload);

        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::FailAfterChunks(2));
        }
        let fail_res = session.read_chunked(Command::GetUseKeys, 0, 196, 0, MAX_PAYLOAD_LEN);
        assert!(fail_res.is_err());
        Ok(())
    }

    #[test]
    fn unknown_firmware_fails_closed() {
        let mock = MockTransport::with_raw_firmware([9, 9, 9, 0xAA, 0, 0, 0, 0]);
        let session = HidSession::from_transport(mock);
        let res = session.refresh_device_info();
        assert!(matches!(res, Err(Error::Firmware { .. })));
    }

    #[test]
    fn concurrent_threads_serialize_cleanly_through_session() -> Result<()> {
        let session = HidSession::from_transport(MockTransport::fw_2_0_0_7());
        let results: Result<Vec<Vec<u8>>> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..6 {
                let s = session.clone();
                handles.push(scope.spawn(move || {
                    let reply = s.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
                    Ok::<Vec<u8>, Error>(reply.data)
                }));
            }
            let mut collected = Vec::new();
            for handle in handles {
                let res = handle
                    .join()
                    .map_err(|_| Error::Protocol("worker thread panicked".to_owned()))??;
                collected.push(res);
            }
            Ok(collected)
        });
        for data in results? {
            assert_eq!(data, vec![0x01, 0x06, 0x18, 0x04]);
        }
        Ok(())
    }

    #[test]
    fn write_frame_key_invalidation_clears_session_key_so_next_write_renegotiates() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let _ = session.refresh_device_info()?;
        let initial_key = session.session_key()?;
        assert!(initial_key.is_some());

        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::KeyInvalidated(0x22));
        }

        let err = session.write_frame(Command::SetSleepCfg, 0, 0, &[1, 7, 18, 4]);
        assert!(matches!(err, Err(Error::Protocol(_))));
        assert_eq!(session.session_key()?, None);

        let write_ok = session.write_frame(Command::SetSleepCfg, 0, 0, &[1, 7, 18, 4])?;
        assert_eq!(write_ok.cmd, Command::SetSleepCfg.as_u8());
        assert!(session.session_key()?.is_some());

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let ee_count = count_opcode(guard.tx_commands(), Command::SetSecretKey.as_u8());
        let flash_sleep = guard.sleep_bytes();
        drop(guard);
        assert_eq!(ee_count, 2);
        assert_eq!(flash_sleep, [1, 7, 18, 4]);

        let read_back = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
        assert_eq!(read_back.data, vec![1, 7, 18, 4]);
        Ok(())
    }

    #[test]
    fn cold_device_info_recovers_from_transient_disconnect() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::Disconnected);
        }

        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let info = session.device_info()?;
        assert_eq!(info.firmware.version, "2.0.0.7");
        assert!(session.capabilities()?.supports_per_key_rgb);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let reconnects = guard.reconnect_count();
        drop(guard);
        assert_eq!(reconnects, 1);

        // Also verify disconnect during 0xA1 inside cold refresh_device_info_locked recovers cleanly.
        let mock2 = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session2 = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock2)));
        // Establish key first, then disconnect on GetFirmwareInfo inside cold device_info().
        let _ = session2.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
        {
            let mut guard = mock2
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::Disconnected);
        }
        let info2 = session2.device_info()?;
        assert_eq!(info2.firmware.version, "2.0.0.7");
        let guard2 = mock2
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        assert_eq!(guard2.reconnect_count(), 1);
        drop(guard2);
        Ok(())
    }

    struct ReconnectSwapTransport {
        current: MockTransport,
        on_reconnect: Option<MockTransport>,
    }

    struct SharedSwapTransport(Arc<Mutex<ReconnectSwapTransport>>);

    impl Transport for SharedSwapTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| Error::Protocol("test swap mutex poisoned".to_owned()))?;
            guard.current.exchange(request, expected_cmd)
        }

        fn reconnect(&mut self) -> Result<()> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| Error::Protocol("test swap mutex poisoned".to_owned()))?;
            if let Some(replacement) = guard.on_reconnect.take() {
                guard.current = replacement;
            }
            guard.current.reconnect()
        }
    }

    #[test]
    fn failed_firmware_refresh_after_reconnect_does_not_return_stale_cache() -> Result<()> {
        let state = Arc::new(Mutex::new(ReconnectSwapTransport {
            current: MockTransport::fw_2_0_0_7(),
            on_reconnect: Some(MockTransport::with_raw_firmware([
                9, 9, 9, 0xAA, 1, 0, 0, 0,
            ])),
        }));
        let session = HidSession::from_transport(SharedSwapTransport(Arc::clone(&state)));

        let initial = session.device_info()?;
        assert_eq!(initial.firmware.version, "2.0.0.7");

        {
            let mut guard = state
                .lock()
                .map_err(|_| Error::Protocol("test swap mutex poisoned".to_owned()))?;
            guard.current.push_fault(MockFault::Disconnected);
        }

        let read_err = session.read_frame(Command::GetSleepInfo, 4, 0, 0);
        assert!(matches!(read_err, Err(Error::Firmware { .. })));
        assert_eq!(session.session_key()?, None);

        assert!(matches!(session.device_info(), Err(Error::Firmware { .. })));
        assert_eq!(session.session_key()?, None);
        assert!(matches!(
            session.capabilities(),
            Err(Error::Firmware { .. })
        ));
        Ok(())
    }

    struct NonHandshakeFaultTransport {
        mock: Arc<Mutex<MockTransport>>,
        faults: Arc<Mutex<std::collections::VecDeque<MockFault>>>,
    }

    impl Transport for NonHandshakeFaultTransport {
        fn exchange(&mut self, request: &[u8; 64], expected_cmd: u8) -> Result<[u8; 64]> {
            if expected_cmd != Command::SetSecretKey.as_u8() {
                let maybe_fault = self
                    .faults
                    .lock()
                    .map_err(|_| Error::Protocol("test fault queue mutex poisoned".to_owned()))?
                    .pop_front();
                if let Some(fault) = maybe_fault {
                    let mut guard = self
                        .mock
                        .lock()
                        .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
                    guard.push_fault(fault);
                }
            }
            let mut guard = self
                .mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.exchange(request, expected_cmd)
        }

        fn reconnect(&mut self) -> Result<()> {
            let mut guard = self
                .mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.reconnect()
        }
    }

    #[test]
    fn failed_read_retry_clears_session_key_so_next_write_renegotiates() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let faults = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let session = HidSession::from_transport(NonHandshakeFaultTransport {
            mock: Arc::clone(&mock),
            faults: Arc::clone(&faults),
        });

        let _ = session.refresh_device_info()?;
        assert!(session.session_key()?.is_some());

        {
            let mut queue = faults
                .lock()
                .map_err(|_| Error::Protocol("test fault queue mutex poisoned".to_owned()))?;
            queue.push_back(MockFault::KeyInvalidated(0x22));
            queue.push_back(MockFault::KeyInvalidated(0x33));
        }

        let read_err = session.read_frame(Command::GetSleepInfo, 4, 0, 0);
        assert!(matches!(read_err, Err(Error::Protocol(_))));
        assert_eq!(session.session_key()?, None);

        {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            let active_key = guard.active_session_key();
            let ee_count = count_opcode(guard.tx_commands(), Command::SetSecretKey.as_u8());
            drop(guard);
            assert_eq!(active_key, 0x33);
            assert_eq!(ee_count, 2);
        }

        let write_ok = session.write_frame(Command::SetSleepCfg, 0, 0, &[1, 7, 24, 4])?;
        assert_eq!(write_ok.cmd, Command::SetSleepCfg.as_u8());
        assert!(session.session_key()?.is_some());

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let flash_sleep = guard.sleep_bytes();
        let ee_count = count_opcode(guard.tx_commands(), Command::SetSecretKey.as_u8());
        drop(guard);
        assert_eq!(flash_sleep, [1, 7, 24, 4]);
        assert_eq!(ee_count, 3);

        let read_back = session.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
        assert_eq!(read_back.data, vec![1, 7, 24, 4]);
        Ok(())
    }

    #[test]
    fn write_frames_fixed_addr_batches_at_same_addr_and_fails_closed() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let _ = session.refresh_device_info()?;

        let oversized = [0u8; MAX_PAYLOAD_LEN + 1];
        let invalid = session.write_frames_fixed_addr(
            Command::SetSignalColor,
            0,
            1,
            &[&[0, 0x10, 0x20, 0x30], &oversized],
        );
        assert!(matches!(invalid, Err(Error::Validation(_))));

        session.write_frames_fixed_addr(Command::SetSignalColor, 0, 1, &[])?;

        let batch1 = [0u8, 0x11, 0x22, 0x33, 1, 0x44, 0x55, 0x66];
        let batch2 = [2u8, 0x77, 0x88, 0x99];
        session.write_frames_fixed_addr(Command::SetSignalColor, 0, 1, &[&batch1, &batch2])?;

        {
            let guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            let win_rgb = guard.per_key_rgb(1).unwrap_or(&[]).to_vec();
            let mac_rgb = guard.per_key_rgb(0).unwrap_or(&[]).to_vec();
            drop(guard);
            assert_eq!(
                win_rgb.get(..9),
                Some([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99].as_slice())
            );
            assert_eq!(mac_rgb.get(..9), Some([0u8; 9].as_slice()));
        }

        {
            let mut guard = mock
                .lock()
                .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
            guard.push_fault(MockFault::FailAfterChunks(1));
        }

        let fail_batch1 = [3u8, 0xAA, 0xBB, 0xCC];
        let fail_batch2 = [4u8, 0xDD, 0xEE, 0xFF];
        let fail_res = session.write_frames_fixed_addr(
            Command::SetSignalColor,
            0,
            1,
            &[&fail_batch1, &fail_batch2],
        );
        assert!(fail_res.is_err());
        assert_eq!(session.session_key()?, None);

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        let win_rgb = guard.per_key_rgb(1).unwrap_or(&[]);
        assert_eq!(
            win_rgb.get(9..15),
            Some([0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x00].as_slice())
        );
        drop(guard);
        Ok(())
    }

    #[test]
    fn with_rmw_lock_serializes_multi_step_operations_without_interleaving() -> Result<()> {
        let mock = Arc::new(Mutex::new(MockTransport::fw_2_0_0_7()));
        let session = HidSession::from_transport(SharedMockTransport(Arc::clone(&mock)));
        let _ = session.refresh_device_info()?;

        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..4 {
                let s = session.clone();
                handles.push(scope.spawn(move || {
                    s.with_rmw_lock(|| {
                        let cur = s.read_frame(Command::GetSleepInfo, 4, 0, 0)?;
                        std::thread::yield_now();
                        let [en, l1, l2, res, ..] = cur.data.as_slice() else {
                            return Err(Error::Protocol("unexpected sleep len".to_owned()));
                        };
                        let _ = s.write_frame(
                            Command::SetSleepCfg,
                            0,
                            0,
                            &[*en, l1.saturating_add(1), *l2, *res],
                        )?;
                        Ok(())
                    })
                }));
            }
            for handle in handles {
                handle
                    .join()
                    .map_err(|_| Error::Protocol("RMW test worker panicked".to_owned()))??;
            }
            Ok::<(), Error>(())
        })?;

        let guard = mock
            .lock()
            .map_err(|_| Error::Protocol("test mock mutex poisoned".to_owned()))?;
        assert_eq!(guard.sleep_bytes(), [0x01, 0x0A, 0x18, 0x04]);
        let sleep_ops: Vec<u8> = guard
            .tx_commands()
            .iter()
            .copied()
            .filter(|&c| c == Command::GetSleepInfo.as_u8() || c == Command::SetSleepCfg.as_u8())
            .collect();
        drop(guard);
        assert_eq!(
            sleep_ops,
            vec![
                Command::GetSleepInfo.as_u8(),
                Command::SetSleepCfg.as_u8(),
                Command::GetSleepInfo.as_u8(),
                Command::SetSleepCfg.as_u8(),
                Command::GetSleepInfo.as_u8(),
                Command::SetSleepCfg.as_u8(),
                Command::GetSleepInfo.as_u8(),
                Command::SetSleepCfg.as_u8(),
            ]
        );
        Ok(())
    }
}
