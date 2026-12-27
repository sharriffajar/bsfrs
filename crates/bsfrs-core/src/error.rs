use core::fmt;

/// Maximum allowed single packet size (64 MiB).
pub const MAX_PACKET_SIZE: usize = 64 * 1024 * 1024;
/// Maximum allowed extradata (avcC / hvcC / ASC) size (1 MiB).
pub const MAX_EXTRADATA_SIZE: usize = 1024 * 1024;
/// Maximum allowed NAL units or OBUs in a single packet.
pub const MAX_UNIT_COUNT: usize = 65_536;

/// Error type for bitstream filter operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BsfError {
    /// Input data violated the bitstream syntax.
    InvalidData(&'static str),
    /// Input ended unexpectedly while parsing a header or payload.
    Truncated(&'static str),
    /// NAL unit length prefix size is not one of 1, 2, or 4 bytes.
    InvalidLengthSize(u8),
    /// Feature or configuration is valid in spec but not supported here.
    Unsupported(&'static str),
    /// Input or output exceeded the configured safety limit.
    SizeLimitExceeded,
}

impl fmt::Display for BsfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidData(msg) => write!(f, "invalid bitstream data: {msg}"),
            Self::Truncated(msg) => write!(f, "truncated bitstream data: {msg}"),
            Self::InvalidLengthSize(n) => {
                write!(f, "invalid NAL length size: {n} (expected 1, 2, or 4)")
            }
            Self::Unsupported(msg) => write!(f, "unsupported bitstream feature: {msg}"),
            Self::SizeLimitExceeded => write!(f, "bitstream size limit exceeded"),
        }
    }
}

impl std::error::Error for BsfError {}

/// Convenience result alias for `bsfrs-core`.
pub type Result<T> = core::result::Result<T, BsfError>;
