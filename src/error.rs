use std::fmt;
use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VelZipError {
    Io(String),
    InvalidFormat(String),
    IntegrityMismatch(String),
    UnsafePath(String),
    Unsupported(String),
    LimitExceeded(String),
    ExternalTool(String),
    Other(String),
}

pub type VelZipResult<T> = Result<T, VelZipError>;

impl fmt::Display for VelZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VelZipError::Io(s)
            | VelZipError::InvalidFormat(s)
            | VelZipError::IntegrityMismatch(s)
            | VelZipError::UnsafePath(s)
            | VelZipError::Unsupported(s)
            | VelZipError::LimitExceeded(s)
            | VelZipError::ExternalTool(s)
            | VelZipError::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for VelZipError {}

impl From<io::Error> for VelZipError {
    fn from(err: io::Error) -> Self {
        VelZipError::Io(err.to_string())
    }
}

impl From<String> for VelZipError {
    fn from(s: String) -> Self {
        let lower = s.to_ascii_lowercase();
        if lower.contains("sha-256") || lower.contains("integrity") {
            VelZipError::IntegrityMismatch(s)
        } else if lower.contains("zip-slip")
            || lower.contains("unsafe")
            || lower.contains("symlink")
        {
            VelZipError::UnsafePath(s)
        } else if lower.contains("unsupported") || lower.contains("unavailable") {
            VelZipError::Unsupported(s)
        } else if lower.contains("exceeds") || lower.contains("limit") || lower.contains("overflow")
        {
            VelZipError::LimitExceeded(s)
        } else if lower.contains("tar ") || lower.contains("rar") || lower.contains("execute") {
            VelZipError::ExternalTool(s)
        } else if lower.contains("corrupt")
            || lower.contains("invalid")
            || lower.contains("truncated")
            || lower.contains("magic")
        {
            VelZipError::InvalidFormat(s)
        } else {
            VelZipError::Other(s)
        }
    }
}

impl From<&str> for VelZipError {
    fn from(s: &str) -> Self {
        VelZipError::from(s.to_string())
    }
}
