#[cfg(feature = "local")]
pub(crate) const SENTINEL_HOST: &str = "https://sentinel-local.weilliptic.ai";
#[cfg(not(feature = "local"))]
pub(crate) const SENTINEL_HOST: &str = "https://sentinel.weilliptic.ai";
pub(crate) const DEFAULT_CONCURRENCY: usize = 64;