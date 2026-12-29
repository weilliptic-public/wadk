//! Default endpoint and limits used by [`WeilClient`](crate::wallet::WeilClient).

/// Base URL of the public WeilChain Sentinel gateway, used unless another
/// host is passed to the client.
pub const SENTINEL_HOST: &str = "https://sentinel.weilliptic.ai";

/// Default maximum number of concurrent transaction submissions per client.
pub const DEFAULT_CONCURRENCY: usize = 64;

/// Maximum time to wait for a TCP/TLS connection to the gateway. Responses
/// themselves are not time-limited, since streaming calls can run for a while.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
