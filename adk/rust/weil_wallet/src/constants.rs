//! Default endpoint and limits used by [`WeilClient`](crate::WeilClient).

/// Base URL of the public WeilChain Sentinel gateway, used unless another
/// host is passed to the client.
pub const SENTINEL_HOST: &str = "https://sentinel.weilliptic.ai";

/// Default maximum number of concurrent transaction submissions per client.
pub const DEFAULT_CONCURRENCY: usize = 64;
