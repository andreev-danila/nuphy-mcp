use thiserror::Error;

/// Top-level error type for protocol parsing and USB HID operations.
#[derive(Debug, Error)]
pub enum Error {
    /// USB HID subsystem or device I/O error.
    #[error("HID I/O error: {0}")]
    Hid(#[from] hidapi::HidError),

    /// Target NuPhy Air75 V3 control interface was not found.
    #[error("NuPhy Air75 V3 USB HID control interface not found")]
    DeviceNotFound,

    /// Reply read timed out without matching response.
    #[error("timed out waiting for HID reply to command 0x{cmd:02x}")]
    Timeout { cmd: u8 },

    /// Invalid outgoing or incoming protocol frame.
    #[error("protocol error: {0}")]
    Protocol(String),

    /// Input or parameter validation error.
    #[error("validation error: {0}")]
    Validation(String),

    /// Atomic backup persistence, integrity, or restore guard error.
    #[error("backup error: {0}")]
    Backup(String),

    /// Unsupported or unverified keyboard firmware error (fail-closed).
    #[error("unsupported firmware {firmware}: {reason}")]
    Firmware { firmware: String, reason: String },
}

impl Error {
    /// Returns `true` when the transport error can be recovered by dropping and reopening HID.
    pub(crate) const fn is_reconnectable(&self) -> bool {
        matches!(
            self,
            Self::Hid(_) | Self::DeviceNotFound | Self::Timeout { .. }
        )
    }
}

/// Convenience result alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;
