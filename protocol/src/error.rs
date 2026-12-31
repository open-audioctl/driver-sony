//! Error types returned by `open-audioctl-sony` protocol and firmware routines.

use std::fmt;

use open_audioctl_airoha::AirohaError;
use open_audioctl_transport::TransportError;

/// Error produced by Sony MDR protocol operations, dry-run validation, or firmware updates.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SonyError {
    /// Requested command or feature is not supported by this model or firmware.
    UnsupportedCommand(&'static str),
    /// Caller supplied invalid arguments or out-of-range values.
    InvalidArgs(String),
    /// Confirmation or permission prerequisite was not satisfied.
    AccessDenied(&'static str),
    /// Feature or hardware state is currently unavailable or precondition failed.
    Unavailable(String),
    /// Concurrent hardware state modification conflict (e.g. stale EQ curve revision).
    Conflict(String),
    /// Device confirmation notification did not match the requested state.
    Mismatch {
        /// Expected state description.
        expected: String,
        /// Observed state description.
        observed: String,
    },
    /// Operation timed out waiting for hardware response.
    Timeout(&'static str),
    /// Operation was cancelled by caller.
    Cancelled(String),
    /// Malformed or unexpected wire frame, XML, or firmware header.
    Protocol(String),
    /// Firmware signature, digest, size, or image verification failed.
    Verification(String),
    /// Underlying RFCOMM, HTTP, or stream transport error.
    Transport(String),
    /// Hardware did not return a valid status payload for an exchange.
    NoLiveStatus {
        /// Operation that was attempted.
        attempted: &'static str,
        /// Diagnostic hex or reason detail.
        detail: String,
    },
}

impl fmt::Display for SonyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCommand(msg) | Self::AccessDenied(msg) | Self::Timeout(msg) => {
                write!(f, "{msg}")
            }
            Self::InvalidArgs(msg)
            | Self::Unavailable(msg)
            | Self::Conflict(msg)
            | Self::Cancelled(msg)
            | Self::Protocol(msg)
            | Self::Verification(msg) => write!(f, "{msg}"),
            Self::Mismatch { observed, expected } => {
                write!(
                    f,
                    "state mismatch: expected {expected}, observed {observed}"
                )
            }
            Self::Transport(msg) => write!(f, "sony transport error: {msg}"),
            Self::NoLiveStatus { attempted, detail } => write!(
                f,
                "no valid sony response observed after {attempted}: {detail}"
            ),
        }
    }
}

impl std::error::Error for SonyError {}

impl From<TransportError> for SonyError {
    fn from(err: TransportError) -> Self {
        match err {
            TransportError::Timeout(_) => Self::Timeout("sony transport operation timed out"),
            TransportError::Cancelled(msg) => Self::Cancelled(msg),
            TransportError::Protocol(msg) => Self::Protocol(msg),
            other => Self::Transport(other.to_string()),
        }
    }
}

impl From<AirohaError> for SonyError {
    fn from(err: AirohaError) -> Self {
        match err {
            AirohaError::InvalidArgs(msg) => Self::InvalidArgs(msg),
            AirohaError::Precondition(msg) => Self::Unavailable(msg),
            AirohaError::Verification(msg) => Self::Verification(msg),
            AirohaError::Transport(msg) => Self::Transport(msg),
            AirohaError::Protocol(msg) => Self::Protocol(msg),
            AirohaError::Timeout(_) => Self::Timeout("airoha fota operation timed out"),
            AirohaError::Cancelled(msg) => Self::Cancelled(msg),
            other => Self::Protocol(other.to_string()),
        }
    }
}
