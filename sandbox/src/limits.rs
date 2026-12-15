use std::time::Duration;

use crate::config::LimitsConfig;

const MIB: usize = 1024 * 1024;

/// Per-call limits (CONTRACT.md §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub memory: usize,
    pub result_json: usize,
    pub attachments: usize,
    pub attachment_bytes: usize,
    pub http_requests: u32,
    pub http_reply_bytes: usize,
    pub chain_reads: u32,
    pub simulations: u32,
    pub continuation_state: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            memory: 64 * MIB,
            result_json: 256 * 1024,
            attachments: 2,
            attachment_bytes: 5 * MIB,
            http_requests: 16,
            http_reply_bytes: 8 * MIB,
            chain_reads: 32,
            simulations: 4,
            continuation_state: 16 * 1024,
        }
    }
}

impl Limits {
    pub const MAX_TIMEOUT: Duration = Duration::from_secs(120);
    pub const MAX_MEMORY: usize = 256 * MIB;
    pub const MAX_HTTP_REQUESTS: u32 = 64;
    pub const MAX_CHAIN_READS: u32 = 128;

    /// The defaults with `[limits]` applied, clamped to the maxima.
    pub fn new(config: &LimitsConfig) -> Self {
        let mut limits = Self::default();
        if let Some(secs) = config.timeout_s {
            limits.timeout = Duration::from_secs(secs.max(1)).min(Self::MAX_TIMEOUT);
        }
        if let Some(mib) = config.memory_mib {
            limits.memory = usize::try_from(mib.max(1))
                .unwrap_or(usize::MAX)
                .saturating_mul(MIB)
                .min(Self::MAX_MEMORY);
        }
        if let Some(requests) = config.http_requests {
            limits.http_requests = requests.min(Self::MAX_HTTP_REQUESTS);
        }
        if let Some(reads) = config.chain_reads {
            limits.chain_reads = reads.min(Self::MAX_CHAIN_READS);
        }
        limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_raised_limits() {
        let limits = Limits::new(&LimitsConfig {
            timeout_s: Some(600),
            memory_mib: Some(1024),
            http_requests: Some(1000),
            chain_reads: Some(64),
        });
        assert_eq!(limits.timeout, Limits::MAX_TIMEOUT);
        assert_eq!(limits.memory, Limits::MAX_MEMORY);
        assert_eq!(limits.http_requests, Limits::MAX_HTTP_REQUESTS);
        assert_eq!(limits.chain_reads, 64);
        assert_eq!(limits.result_json, Limits::default().result_json);
    }
}
