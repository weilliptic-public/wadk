//! # WeilClient — SDK client for WeilChain Applet execution
//!
//! This module exposes two primary client types:
//!
//! - [`WeilClient`]: a reusable HTTP client bound to a wallet, with concurrency
//!   control. It can execute smart-contract (applet) methods on arbitrary contracts,
//!   or create a per-contract handle via [`WeilClient::to_contract_client`].
//! - [`WeilContractClient`]: a thin wrapper around [`WeilClient`] that pins a
//!   specific [`ContractId`], offering `execute` and `execute_with_streaming`.
//!
//! ## How it works
//! 1. Build an `ExecuteArgs` payload for the target applet method.
//! 2. Construct a `TransactionHeader` with a nonce and addressing metadata.
//! 3. Canonicalize the payload (sorted `BTreeMap`), JSON-encode, and **sign** with
//!    the wallet's secp256k1 key.
//! 4. Wrap into a `BaseTransaction` with a default TTL.
//! 5. Submit via the platform API, optionally obtaining a streaming response
//!    ([`streaming::ByteStream`]).
//!
//! ## Concurrency
//! Outbound HTTP submissions are gated by a `Semaphore` (default concurrency is
//! [`DEFAULT_CONCURRENCY`]). Clone the client freely; it is internally `Arc`
//! managed and safe to use across async tasks.
//!
//! ## Multi-account
//! The wallet is held behind a `Mutex` so the active account can be switched
//! at runtime without recreating the client:
//! ```no_run
//! use weil_wallet::{WeilClient, wallet::SelectedAccount};
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = WeilClient::from_wallet_file("wallet.wc", None)?;
//! client.set_account(&SelectedAccount::Derived(1)).await?; // switch to account 1
//! # Ok(())
//! # }
//! ```
#![forbid(unsafe_code)]

use api::{
    request::{SubmitTxnRequest, Transaction, UserTransaction, Verifier},
    PlatformApi,
};
use constants::{CONNECT_TIMEOUT, DEFAULT_CONCURRENCY, SENTINEL_HOST};
use contract::ContractId;
use futures_util::future::BoxFuture;
use reqwest::Client;
use serde::Serialize;
use serde_json::{json, Value};
use std::{future::Future, sync::Arc};
use streaming::ByteStream;
use tokio::sync::{Mutex, Semaphore};
use transaction::{
    value_to_btreemap, BaseTransaction, OrgContext, TransactionHeader, TransactionResult,
    TransactionStatus,
};
use utils::{current_time_millis, hash_sha256, timestamp};
use wallet::{SelectedAccount, Wallet};

const AUDIT_APPLET_SVC_NAME: &str = "auditor::weil";
const COMMIT_DETAILS_COLLECTION: &str = "COMMIT_DETAILS";

/// Request types submitted to the platform API.
pub mod api;
pub mod constants;
/// [`ContractId`], the address of an applet.
pub mod contract;
pub mod errors;
/// Client for the flow registry applet.
pub mod flow_registry;
/// [`ByteStream`], streaming responses from applet calls.
pub mod streaming;
pub mod transaction;
pub mod utils;
pub mod wallet;

/// An agent identity proves who it is by signing messages with its **agent auth
/// key**: once to look up its wallet, and again for every remote signing
/// request. This crate never holds that key. Implement [`AuthSigner`] to sign
/// wherever the key lives (an environment variable, AWS KMS, Vault, an HSM).
///
/// # Signature format
/// Sign the SHA-256 of the message with secp256k1 ECDSA and return the compact
/// 64-byte signature (`r || s`) as hex, without a recovery ID or `0x` prefix.
///
/// # Closure or function: a key you hold in memory
/// Any `async` closure or function matching
/// `F: Fn(Vec<u8>) -> Fut + Send + Sync + 'static`,
/// `Fut: Future<Output = anyhow::Result<String>> + Send + 'static`
/// is an [`AuthSigner`] and can be passed directly to
/// [`WeilClient::from_identity`]:
///
/// ```no_run
/// use weil_wallet::WeilClient;
///
/// # async fn example(identity: &str) -> anyhow::Result<()> {
/// // A closure capturing your key.
/// let signer = |message: Vec<u8>| async move {
///     // Sign `message` with your key, e.g. SHA-256 + secp256k1 ECDSA,
///     // and return the compact 64-byte signature as hex.
///     Ok::<String, anyhow::Error>(todo!("sign {message:?} with your key"))
/// };
/// let client = WeilClient::from_identity(identity, signer, None, None).await?;
///
/// // Or a plain `async fn` with the same signature.
/// async fn sign(message: Vec<u8>) -> anyhow::Result<String> {
///     todo!("sign {message:?} with your key")
/// }
/// let client = WeilClient::from_identity(identity, sign, None, None).await?;
/// # Ok(())
/// # }
/// ```
///
/// # Trait: a signer with state, such as a KMS client
/// Implement [`AuthSigner`] on your own type when the signer holds a client, a
/// key ID or a region:
///
/// ```no_run
/// use futures_util::future::BoxFuture;
/// use weil_wallet::{AuthSigner, WeilClient};
///
/// # struct Kms;
/// # impl Kms {
/// #     async fn sign(&self, _key_id: &str, _message: &[u8]) -> anyhow::Result<String> { Ok(String::new()) }
/// # }
/// struct KmsSigner {
///     kms: Kms,
///     key_id: String,
/// }
///
/// impl AuthSigner for KmsSigner {
///     fn sign(&self, message: Vec<u8>) -> BoxFuture<'_, anyhow::Result<String>> {
///         Box::pin(async move { self.kms.sign(&self.key_id, &message).await })
///     }
/// }
///
/// # async fn example() -> anyhow::Result<()> {
/// let signer = KmsSigner { kms: Kms, key_id: "agent-auth-key".into() };
/// let client = WeilClient::from_identity("weil_...", signer, None, None).await?;
/// # Ok(())
/// # }
/// ```
pub trait AuthSigner: Send + Sync + 'static {
    /// Returns the hex signature of `message`.
    fn sign(&self, message: Vec<u8>) -> BoxFuture<'_, anyhow::Result<String>>;
}

impl<F, Fut> AuthSigner for F
where
    F: Fn(Vec<u8>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = anyhow::Result<String>> + Send + 'static,
{
    fn sign(&self, message: Vec<u8>) -> BoxFuture<'_, anyhow::Result<String>> {
        Box::pin(self(message))
    }
}

/// The secp256k1 implementation whose key types appear in this crate's API
/// (e.g. [`wallet::Wallet::get_public_key`]).
pub use k256;

/// High-level client for interacting with **WeilChain** applet methods.
///
/// Internally wraps a `reqwest::Client`, a signer [`Wallet`] (behind a `Mutex`
/// for multi-account support), and a concurrency limiter. The whole struct is
/// `Clone` (via `Arc`) and safe to share across tasks.
#[derive(Clone)]
pub struct WeilClient {
    http_client: Client,
    wallet: Arc<std::sync::Mutex<Wallet>>,
    semaphore: Arc<Semaphore>,
    audit_contract_id: Arc<Mutex<Option<ContractId>>>,
    sentinel_host: String,
    agent_id: Option<String>,
    auth_signer: Option<Arc<dyn AuthSigner>>,
    default_headers: reqwest::header::HeaderMap,
    accept_invalid_certs: bool,
}

// Default headers may carry session keys, so only their names are printed;
// the wallet's own `Debug` already redacts key material.
impl std::fmt::Debug for WeilClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WeilClient")
            .field("wallet", &self.wallet)
            .field("sentinel_host", &self.sentinel_host)
            .field(
                "default_headers",
                &self.default_headers.keys().collect::<Vec<_>>(),
            )
            .field("accept_invalid_certs", &self.accept_invalid_certs)
            .field("available_permits", &self.semaphore.available_permits())
            .finish_non_exhaustive()
    }
}

impl WeilClient {
    /// Construct a new [`WeilClient`].
    ///
    /// # Arguments
    /// - `wallet`: caller's signing identity.
    /// - `concurrency`: optional maximum number of concurrent HTTP submissions.
    ///   Defaults to [`DEFAULT_CONCURRENCY`].
    ///
    /// TLS certificates are verified. For a development gateway with a
    /// self-signed certificate, see [`WeilClient::danger_accept_invalid_certs`].
    pub fn new(wallet: Wallet, concurrency: Option<usize>) -> Result<Self, anyhow::Error> {
        Ok(Self {
            http_client: Client::builder().connect_timeout(CONNECT_TIMEOUT).build()?,
            wallet: Arc::new(std::sync::Mutex::new(wallet)),
            semaphore: Arc::new(Semaphore::new(match concurrency {
                Some(c) => c,
                None => DEFAULT_CONCURRENCY,
            })),
            audit_contract_id: Arc::new(Mutex::new(None)),
            sentinel_host: SENTINEL_HOST.to_string(),
            agent_id: None,
            auth_signer: None,
            default_headers: reqwest::header::HeaderMap::new(),
            accept_invalid_certs: false,
        })
    }

    /// Construct a [`WeilClient`] from an **agent identity**.
    ///
    /// Resolves the identity's wallet via Sentinel's `/get_agent_wallet` endpoint.
    /// The wallet is masked (no local secret key), so executions automatically
    /// delegate transaction signing to Sentinel's `/sign_payload` endpoint.
    ///
    /// # Arguments
    /// - `identity` — agent identity whose wallet should be resolved.
    /// - `auth_signer` — [`AuthSigner`] for wallet lookup and each remote signing request.
    /// - `concurrency` — max concurrent HTTP submissions (defaults to 64).
    /// - `sentinel_host` — Sentinel base URL (defaults to the configured network's endpoint).
    pub async fn from_identity(
        identity: &str,
        auth_signer: impl AuthSigner,
        concurrency: Option<usize>,
        sentinel_host: Option<String>,
    ) -> Result<Self, anyhow::Error> {
        let wallet = Wallet::from_identity(identity, &auth_signer, sentinel_host.clone()).await?;
        let auth_signer: Arc<dyn AuthSigner> = Arc::new(auth_signer);
        Ok(Self {
            http_client: Client::builder().connect_timeout(CONNECT_TIMEOUT).build()?,
            wallet: Arc::new(std::sync::Mutex::new(wallet)),
            semaphore: Arc::new(Semaphore::new(match concurrency {
                Some(c) => c,
                None => DEFAULT_CONCURRENCY,
            })),
            audit_contract_id: Arc::new(Mutex::new(None)),
            sentinel_host: sentinel_host
                .as_deref()
                .unwrap_or(SENTINEL_HOST)
                .trim_end_matches('/')
                .to_string(),
            agent_id: Some(identity.to_owned()),
            auth_signer: Some(auth_signer),
            default_headers: reqwest::header::HeaderMap::new(),
            accept_invalid_certs: false,
        })
    }

    /// Signs a canonical JSON payload via Sentinel's `/sign_payload` endpoint.
    ///
    /// Used by agent identity clients, whose wallet holds no local secret key.
    /// The [`AuthSigner`] signs a challenge containing the identity, timestamp
    /// and payload hash. Sentinel returns the wallet signature in hex.
    /// Errors if the client has no agent identity, signing fails, Sentinel
    /// returns a non-2xx response or the response has no signature.
    async fn remote_sign(&self, payload: Value) -> anyhow::Result<String> {
        let (Some(agent_id), Some(auth_signer)) = (&self.agent_id, &self.auth_signer) else {
            anyhow::bail!("remote signing requires an agent identity client");
        };
        let payload = value_to_btreemap(payload);
        let digest = hash_sha256(&serde_json::to_vec(&payload)?);
        let timestamp = timestamp() as u64;
        let challenge = [
            b"REMOTE_SIGN:".as_slice(),
            agent_id.as_bytes(),
            &timestamp.to_be_bytes(),
            &digest,
        ]
        .concat();
        let signature = auth_signer.sign(challenge).await?;
        let body = json!({
            "identity": agent_id,
            "timestamp": timestamp,
            "signature": signature,
            "payload": payload,
        });
        let url = format!("{}/sign_payload", self.sentinel_host.trim_end_matches('/'));
        let resp = self.http_client.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("sign_payload failed: HTTP {} {}", status, text);
        }
        let data: Value = resp.json().await?;
        let signed_payload = data
            .get("signature")
            .or_else(|| data.get("Ok"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "sign_payload failed: {}",
                    data.get("Err")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| data.to_string())
                )
            })?;
        Ok(signed_payload.to_string())
    }

    /// Construct a [`WeilClient`] from a `wallet.wc` file.
    /// No sentinel connection required for wallet construction.
    pub fn from_wallet_file<P: AsRef<std::path::Path>>(
        path: P,
        concurrency: Option<usize>,
    ) -> Result<Self, anyhow::Error> {
        let wallet = Wallet::from_wallet_file(path)?;
        Self::new(wallet, concurrency)
    }

    /// Return a copy of this client that talks to the Sentinel at `host`
    /// (e.g. `https://sentinel-local.weilliptic.ai`) instead of
    /// [`SENTINEL_HOST`].
    ///
    /// Use this to target a local, staging or test network with a client
    /// built by [`WeilClient::new`] or [`WeilClient::from_wallet_file`];
    /// [`WeilClient::from_identity`] takes the host as an argument instead.
    pub fn with_sentinel_host(&self, host: impl Into<String>) -> Self {
        let mut client = self.clone();
        client.sentinel_host = host.into().trim_end_matches('/').to_string();
        // Applet addresses differ between networks, so the cached auditor
        // address must not carry over.
        client.audit_contract_id = Arc::new(Mutex::new(None));
        client
    }

    // ── Multi-account management ─────────────────────────────────────────────

    /// Switch the active account used for signing.
    ///
    /// Returns an error if the index is out of bounds. Also drops the cached
    /// audit contract id — it's pinned to whichever account's home pod
    /// resolved it (see `get_audit_contract_id`), so a stale entry from the
    /// previous account must not leak into calls made under the new one.
    pub async fn set_account(&self, selected: &SelectedAccount) -> anyhow::Result<()> {
        {
            let mut wallet = self.lock_wallet();
            wallet.set_index(selected)?;
        }
        *self.audit_contract_id.lock().await = None;
        Ok(())
    }

    /// Return the address of the currently selected account — resolved via
    /// `selected_account` in the wallet file, so this is correct whether the
    /// active account is derived (HD) or externally imported. Callers that
    /// re-derive an address by hand-parsing `derived_accounts` alone will
    /// silently get the wrong wallet whenever `selected_account.type ==
    /// "external"`.
    pub fn current_address(&self) -> String {
        self.lock_wallet().get_address().to_string()
    }

    /// Return the number of derived (HD) accounts in the wallet.
    pub async fn derived_account_count(&self) -> usize {
        self.lock_wallet().derived_account_count()
    }

    /// Return the number of externally added accounts in the wallet.
    pub async fn external_account_count(&self) -> usize {
        self.lock_wallet().external_account_count()
    }

    // ── Internal ─────────────────────────────────────────────────────────────

    /// Resolve and cache the audit applet contract address from the Sentinel API.
    ///
    /// Sends the caller's own `wallet_address` alongside `svc_name` so Sentinel
    /// pins resolution to that wallet's home weilpod (derived server-side from
    /// the pod counter embedded in the address) instead of falling back to a
    /// random pod in its region. Without this, `validate_and_persist_receipt`
    /// can land on a pod whose local `identity::<org>` copy never saw this
    /// wallet's membership — see `get_applet_address_for_service` server-side,
    /// and `weil_hooks::audit::resolve_codensics_contract` /
    /// `weil_hooks::pre_tool::resolve_contract`, which already pin this way.
    async fn get_audit_contract_id(&self) -> anyhow::Result<ContractId> {
        let mut guard = self.audit_contract_id.lock().await;
        if let Some(ref id) = *guard {
            return Ok(id.clone());
        }
        let wallet_address = self.lock_wallet().get_address().to_string();
        let url = format!("{}/get_applet_address", self.sentinel_host);
        let body = json!({ "svc_name": AUDIT_APPLET_SVC_NAME, "wallet_address": wallet_address });
        let resp = self.http_client.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("get_applet_address failed: HTTP {} {}", status, text);
        }
        let data: serde_json::Value = resp.json().await?;
        let address = data
            .get("Ok")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "get_applet_address failed: {}",
                    data.get("Err")
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| data.to_string())
                )
            })?;
        let contract_id = ContractId::new(address.to_string())?;
        *guard = Some(contract_id.clone());
        Ok(contract_id)
    }

    /// Return a copy of this client (same wallet, semaphore and caches) whose
    /// HTTP requests carry the given extra headers, e.g. `x-sticky-key`,
    /// `x-mcp-server-name` and `x-task-id` as sent by the chatbot UI.
    pub fn with_headers<'a>(
        &self,
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> anyhow::Result<Self> {
        let mut map = reqwest::header::HeaderMap::new();
        for (k, v) in headers {
            map.insert(
                reqwest::header::HeaderName::from_bytes(k.as_bytes())?,
                reqwest::header::HeaderValue::from_str(v)?,
            );
        }
        let mut client = self.clone();
        client.default_headers = map;
        client.http_client = client.build_http_client()?;
        Ok(client)
    }

    /// Return a copy of this client that talks to the Sentinel at `host`
    /// (e.g. `https://sentinel-dev.weilliptic.ai`) instead of
    /// [`SENTINEL_HOST`].
    ///
    /// Use this to target a local, staging or test network with a client
    /// built by [`WeilClient::new`] or [`WeilClient::from_wallet_file`];
    /// [`WeilClient::from_identity`] takes the host as an argument instead.
    pub fn with_sentinel_host(&self, host: impl Into<String>) -> Self {
        let mut client = self.clone();
        client.sentinel_host = host.into().trim_end_matches('/').to_string();
        // Applet addresses differ between networks, so the cached auditor
        // address must not carry over.
        client.audit_contract_id = Arc::new(Mutex::new(None));
        client
    }

    /// Return a copy of this client that skips TLS certificate verification.
    ///
    /// **Only** for local development against a gateway with a self-signed
    /// certificate. Never use this in production: anyone on the network path
    /// could then read and tamper with your transactions.
    pub fn danger_accept_invalid_certs(&self, accept: bool) -> anyhow::Result<Self> {
        let mut client = self.clone();
        client.accept_invalid_certs = accept;
        client.http_client = client.build_http_client()?;
        Ok(client)
    }

    /// Lock the wallet. A panic while the lock was held cannot leave a
    /// `Wallet` half-updated (every mutation is a single assignment), so a
    /// poisoned lock is recovered instead of propagating the panic.
    fn lock_wallet(&self) -> std::sync::MutexGuard<'_, Wallet> {
        self.wallet
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn build_http_client(&self) -> anyhow::Result<Client> {
        Ok(Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .danger_accept_invalid_certs(self.accept_invalid_certs)
            .default_headers(self.default_headers.clone())
            .build()?)
    }

    /// Create a [`WeilContractClient`] bound to a specific [`ContractId`].
    pub fn to_contract_client(&self, contract_id: ContractId) -> WeilContractClient {
        WeilContractClient {
            contract_id,
            client: self.clone(),
        }
    }

    /// Execute a contract method and wait for the normal (non-streaming) result.
    ///
    /// Convenience wrapper around [`WeilContractClient::execute`].
    ///
    /// `Ok` means the transaction was submitted and answered, not that it
    /// succeeded: check [`TransactionResult::status`] and the `{"Ok"|"Err": ..}`
    /// envelope in [`TransactionResult::txn_result`].
    pub async fn execute(
        &self,
        contract_id: ContractId,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
        is_non_blocking: Option<bool>,
    ) -> anyhow::Result<TransactionResult> {
        let resp = self
            .to_contract_client(contract_id)
            .execute(method_name, method_args, should_hide_args, is_non_blocking)
            .await?;

        Ok(resp)
    }

    /// Submit a mutate without waiting for its execution; returns the transaction ticket.
    ///
    /// Convenience wrapper around [`WeilContractClient::execute_non_blocking`].
    pub async fn execute_non_blocking(
        &self,
        contract_id: ContractId,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
    ) -> anyhow::Result<String> {
        self.to_contract_client(contract_id)
            .execute_non_blocking(method_name, method_args, should_hide_args)
            .await
    }

    /// Returns the status of a transaction by its ticket (as returned by
    /// [`WeilClient::execute_non_blocking`]). Errors if the ticket is unknown or expired.
    pub async fn get_txn_status(&self, txn_ticket: &str) -> anyhow::Result<TransactionResult> {
        PlatformApi::txn_status(&self.sentinel_host, self.http_client.clone(), txn_ticket).await
    }

    /// Execute a contract method with **remote signing** and wait for the normal
    /// (non-streaming) result.
    ///
    /// Requires an agent identity client. [`WeilClient::execute`] already
    /// selects remote signing automatically for these clients.
    /// Convenience wrapper around [`WeilContractClient::execute_remotely`].
    pub async fn execute_remotely(
        &self,
        contract_id: ContractId,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
        is_non_blocking: Option<bool>,
    ) -> anyhow::Result<TransactionResult> {
        let resp = self
            .to_contract_client(contract_id)
            .execute_remotely(method_name, method_args, should_hide_args, is_non_blocking)
            .await?;

        Ok(resp)
    }

    /// Execute a contract method with **streaming** response semantics.
    ///
    /// Convenience wrapper around [`WeilContractClient::execute_with_streaming`].
    pub async fn execute_with_streaming(
        &self,
        contract_id: ContractId,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
    ) -> anyhow::Result<ByteStream> {
        let resp = self
            .to_contract_client(contract_id)
            .execute_with_streaming(method_name, method_args, should_hide_args)
            .await?;

        Ok(resp)
    }

    /// Submit an audit log entry to the on-chain auditor applet.
    ///
    /// Resolves the audit contract id, attaches the caller's org name, and
    /// executes the `audit` method. Returns the raw `txn_result` string.
    pub async fn audit(&self, log: String) -> anyhow::Result<String> {
        let contract_id = self.get_audit_contract_id().await?;
        let method_name = "audit";

        #[derive(Serialize)]
        struct AuditArgs {
            log: String,
            org: Option<String>,
        }

        let org = self.lock_wallet().org().map(|o| o.name.clone());

        let method_args = serde_json::to_string(&AuditArgs { log, org })?;

        let resp = self
            .execute(
                contract_id,
                method_name.to_string(),
                method_args,
                Some(false),
                Some(true),
            )
            .await?;
        let resp = ensure_succeeded("audit", resp)?;

        let txn_result = resp.txn_result;

        Ok(txn_result)
    }

    /// Persists a receipt and associates it with a source-control commit hash.
    ///
    /// This is a two-step operation:
    ///
    /// 1. The receipt content is uploaded with an HTTP `POST` to Sentinel's
    ///    `/persist_in_s3` endpoint. The commit hash is used as the object key
    ///    and the object is stored in the `COMMIT_DETAILS` collection.
    /// 2. Sentinel's returned storage id is passed to the audit applet's
    ///    `persist_receipt_for_commit` method, which records the mapping from
    ///    `commit_hash` to that id.
    ///
    /// The Sentinel host is selected by the crate configuration: the `local`
    /// feature uses the local Sentinel deployment, while the default build uses
    /// the production deployment.
    ///
    /// Returns the audit applet transaction result. Transport errors, non-2xx
    /// Sentinel responses, invalid Sentinel responses, and applet execution
    /// failures are returned as errors.
    pub async fn persist_receipt_for_commit(
        &self,
        commit_hash: String,
        receipt: String,
    ) -> anyhow::Result<String> {
        let url = format!("{}/persist_in_s3", self.sentinel_host);
        let request_body = json!({
            "content": receipt,
            "key": commit_hash.clone(),
            "collection": COMMIT_DETAILS_COLLECTION,
        });

        let response = self
            .http_client
            .post(&url)
            .json(&request_body)
            .send()
            .await?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            anyhow::bail!(
                "persist receipt failed on sentinel: HTTP {} {}",
                status,
                text
            );
        }

        #[derive(serde::Deserialize)]
        struct PersistCommitDetailsResponse {
            id: String,
        }

        let persisted_receipt_id = response
            .json::<PersistCommitDetailsResponse>()
            .await
            .map_err(|e| anyhow::anyhow!("failed to parse commit details response: {}", e))?
            .id;

        let contract_id = self.get_audit_contract_id().await?;
        let method_name = "persist_receipt_for_commit";

        #[derive(Serialize)]
        struct PersistReceiptArgs {
            commit_hash: String,
            receipt: String,
        }

        let method_args = serde_json::to_string(&PersistReceiptArgs {
            commit_hash,
            receipt: persisted_receipt_id,
        })?;

        let resp = self
            .execute(
                contract_id,
                method_name.to_string(),
                method_args,
                Some(false),
                Some(false),
            )
            .await?;
        let resp = ensure_succeeded("persist_receipt_for_commit", resp)?;

        let txn_result = resp.txn_result;

        Ok(txn_result)
    }

    /// Reads back the receipt content currently persisted for `commit_hash`,
    /// or `None` if nothing has been persisted for it yet.
    ///
    /// Used by the same-turn-commit-gap amend path (`weil_hooks::audit::
    /// amend_commit_receipt`) to fetch the payload an agent-run mid-turn
    /// commit already shipped — with empty prompts/usage, since that commit
    /// landed before Stop had computed them — so it can be merged and
    /// re-persisted under the same `commit_hash` via
    /// [`WeilClient::persist_receipt_for_commit`].
    pub async fn get_receipt_for_commit(
        &self,
        commit_hash: String,
    ) -> anyhow::Result<Option<String>> {
        let contract_id = self.get_audit_contract_id().await?;
        let method_name = "get_receipt_for_commit";

        #[derive(Serialize)]
        struct GetReceiptForCommitArgs {
            commit_hash: String,
        }

        let method_args = serde_json::to_string(&GetReceiptForCommitArgs { commit_hash })?;

        let resp = self
            .execute(
                contract_id,
                method_name.to_string(),
                method_args,
                Some(false),
                Some(false),
            )
            .await?;
        let resp = ensure_succeeded("get_receipt_for_commit", resp)?;

        // `txn_result` is double-wrapped: the platform puts every contract
        // call's result in a `{"Ok": ...}`/`{"Err": ...}` envelope, and "Ok"'s
        // value is itself the callee's return value *re-serialized to a JSON
        // string* rather than embedded directly (confirmed empirically: a
        // live capture returned `Ok` as a quoted, escaped JSON string whose
        // *content* was our `CommitReceiptPayload` text, not the object
        // itself). So this needs two decode passes: unwrap the envelope, then
        // parse the resulting string to reach the actual `Option<String>`.
        let envelope: Value = serde_json::from_str(&resp.txn_result)
            .map_err(|e| anyhow::anyhow!("failed to parse get_receipt_for_commit response: {e}"))?;

        if let Some(err) = envelope.get("Err") {
            anyhow::bail!("get_receipt_for_commit returned an error: {err}");
        }
        let ok_value = envelope.get("Ok").cloned().unwrap_or(envelope);

        let inner: Value = match ok_value {
            Value::Null => return Ok(None),
            Value::String(s) => serde_json::from_str(&s).map_err(|e| {
                anyhow::anyhow!("failed to parse get_receipt_for_commit inner value: {e}")
            })?,
            other => other,
        };

        match inner {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s)),
            other => anyhow::bail!("unexpected get_receipt_for_commit payload shape: {other}"),
        }
    }

    /// Uploads a receipt (trace + transcript) to cloud storage via the `audit_me`
    /// contract's `validate_and_persist_receipt` method.
    ///
    /// The caller's org and subgroup are extracted from the wallet export so that
    /// the contract can verify identity using the caller's actual subgroup — not a
    /// hardcoded group name.
    pub async fn persist_receipt_in_s3(&self, content: String) -> anyhow::Result<String> {
        let contract_id = self.get_audit_contract_id().await?;
        let method_name = "validate_and_persist_receipt";

        #[derive(Serialize)]
        struct PersistReceiptInS3Args {
            org: Option<String>,
            subgroup: Option<String>,
            hash: String,
            content: String,
        }

        let hash = hex::encode(hash_sha256(content.as_bytes()));
        let (org, subgroup) = {
            let wallet = self.lock_wallet();
            (
                wallet.org().map(|o| o.name.clone()),
                wallet.org().and_then(|o| o.subgroup.clone()),
            )
        };

        let method_args = serde_json::to_string(&PersistReceiptInS3Args {
            org,
            subgroup,
            hash,
            content,
        })?;

        let resp = self
            .execute(
                contract_id,
                method_name.to_string(),
                method_args,
                Some(false),
                Some(false),
            )
            .await?;
        let resp = ensure_succeeded("persist_receipt_in_s3", resp)?;

        let txn_result = resp.txn_result;

        Ok(txn_result)
    }

    /// Indexes one prompt and its receipts through the audit contract's
    /// `index_prompt` method, using the SHA-256 of `prompt_text` as the prompt id
    /// and the wallet's org name as namespace.
    ///
    /// # Errors
    /// If the audit contract cannot be resolved or the transaction fails.
    pub async fn index_prompt_in_bigquery(
        &self,
        prompt_text: String,
        receipts: Vec<String>,
    ) -> Result<(), anyhow::Error> {
        let contract_id = self.get_audit_contract_id().await?;
        let org = self.lock_wallet().org().map(|o| o.name.clone());
        let prompt_id = hex::encode(hash_sha256(prompt_text.as_bytes()));
        let namespace = org.clone().unwrap_or_default();

        #[derive(Serialize)]
        struct Args {
            org: Option<String>,
            namespace: String,
            prompt_text: String,
            prompt_id: String,
            receipts: Vec<String>,
        }

        let args = Args {
            org,
            namespace,
            prompt_text,
            prompt_id,
            receipts,
        };

        let resp = self
            .execute(
                contract_id,
                "index_prompt".to_string(),
                serde_json::to_string(&args)?,
                None,
                None,
            )
            .await?;
        ensure_succeeded("index_prompt_in_bigquery", resp)?;

        Ok(())
    }

    /// Indexes multiple prompts in a single on-chain transaction.
    ///
    /// Each `(prompt_text, receipts)` pair is converted into a `PromptEntry`
    /// with a SHA-256-derived `prompt_id` and the org name as `namespace`.
    /// The `audit_me` contract qualifies each `prompt_id` with the caller's
    /// wallet address before forwarding the batch to Sentinel.
    pub async fn batch_index_prompts(
        &self,
        prompts: Vec<(String, Vec<String>)>,
    ) -> Result<(), anyhow::Error> {
        let contract_id = self.get_audit_contract_id().await?;
        let org = self.lock_wallet().org().map(|o| o.name.clone());
        let namespace = org.clone().unwrap_or_default();

        #[derive(Serialize)]
        struct PromptEntry {
            namespace: String,
            prompt_text: String,
            prompt_id: String,
            receipts: Vec<String>,
        }

        #[derive(Serialize)]
        struct Args {
            org: Option<String>,
            prompts: Vec<PromptEntry>,
        }

        let entries: Vec<PromptEntry> = prompts
            .into_iter()
            .map(|(prompt_text, receipts)| {
                let prompt_id = hex::encode(hash_sha256(prompt_text.as_bytes()));
                PromptEntry {
                    namespace: namespace.clone(),
                    prompt_text,
                    prompt_id,
                    receipts,
                }
            })
            .collect();

        let args = Args {
            org,
            prompts: entries,
        };

        let resp = self
            .execute(
                contract_id,
                "batch_index_prompts".to_string(),
                serde_json::to_string(&args)?,
                None,
                None,
            )
            .await?;
        ensure_succeeded("batch_index_prompts", resp)?;

        Ok(())
    }
}

/// Canonicalized execution arguments for smart-contract invocation.
///
/// These fields are submitted to the platform API inside a signed transaction.
#[derive(Clone, Serialize)]
struct ExecuteArgs {
    /// Target contract/applet identifier.
    contract_address: ContractId,
    /// Exported method to call on the contract.
    contract_method: Arc<String>,
    /// JSON-encoded input payload (if any), wrapped for cheap cloning.
    contract_input_bytes: Option<Arc<String>>,
    should_hide_args: bool,
}

/// Turn a submitted transaction that the chain rejected, or whose applet
/// method returned `Err`, into an error. Non-blocking submissions (still
/// `InProgress`, empty result) pass through.
fn ensure_succeeded(method: &str, resp: TransactionResult) -> anyhow::Result<TransactionResult> {
    if resp.status == TransactionStatus::Failed {
        anyhow::bail!("`{}` transaction failed: {}", method, resp.txn_result);
    }

    if let Ok(envelope) = serde_json::from_str::<Value>(&resp.txn_result) {
        if let Some(err) = envelope.get("Err") {
            anyhow::bail!("`{}` returned an error: {}", method, err);
        }
    }

    Ok(resp)
}

/// Per-contract view over a [`WeilClient`], used to call methods on a single applet.
#[derive(Debug, Clone)]
pub struct WeilContractClient {
    contract_id: ContractId,
    client: WeilClient,
}

impl WeilContractClient {
    /// Execute an exported method of the bound applet (non-streaming).
    ///
    /// Builds, signs, and submits a transaction; resolves to a [`TransactionResult`].
    pub async fn execute(
        &self,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
        is_non_blocking: Option<bool>,
    ) -> anyhow::Result<TransactionResult> {
        let (base_txn, signature, args) = self
            .sign_and_construct_txn(method_name, method_args, should_hide_args.unwrap_or(true))
            .await?;

        let resp = self
            .hit_api(
                signature,
                &base_txn,
                args,
                is_non_blocking.unwrap_or(false),
                |payload: SubmitTxnRequest,
                 http_client: Client,
                 host: String,
                 is_non_blocking: bool| {
                    PlatformApi::submit_transaction(host, payload, http_client, is_non_blocking)
                },
            )
            .await;

        resp
    }

    /// Submit a mutate on the bound applet without waiting for its execution; returns the
    /// transaction ticket, to be followed with [`WeilClient::get_txn_status`].
    pub async fn execute_non_blocking(
        &self,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
    ) -> anyhow::Result<String> {
        let (base_txn, signature, args) = self
            .sign_and_construct_txn(method_name, method_args, should_hide_args.unwrap_or(true))
            .await?;

        self.hit_api(
            signature,
            &base_txn,
            args,
            true,
            |payload: SubmitTxnRequest,
             http_client: Client,
             host: String,
             _is_non_blocking: bool| {
                PlatformApi::submit_transaction_non_blocking(host, payload, http_client)
            },
        )
        .await
    }

    /// Execute an exported method of the bound applet with **remote signing**
    /// (non-streaming).
    ///
    /// Builds the transaction, signs it via Sentinel's `/sign_payload` endpoint
    /// instead of a local secret key, and submits it; resolves to a
    /// [`TransactionResult`].
    pub async fn execute_remotely(
        &self,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
        is_non_blocking: Option<bool>,
    ) -> anyhow::Result<TransactionResult> {
        anyhow::ensure!(
            self.client.agent_id.is_some(),
            "remote signing requires an agent identity client"
        );
        self.execute(method_name, method_args, should_hide_args, is_non_blocking)
            .await
    }

    /// Execute an exported method of the bound applet and return a **streaming** response.
    ///
    /// Suitable for methods that produce incremental output (`ByteStream`).
    pub async fn execute_with_streaming(
        &self,
        method_name: String,
        method_args: String,
        should_hide_args: Option<bool>,
    ) -> anyhow::Result<ByteStream> {
        let (base_txn, signature, args) = self
            .sign_and_construct_txn(method_name, method_args, should_hide_args.unwrap_or(true))
            .await?;

        let resp = self
            .hit_api(
                signature,
                &base_txn,
                args,
                false,
                |payload: SubmitTxnRequest,
                 http_client: Client,
                 host: String,
                 _is_non_blocking: bool| {
                    PlatformApi::submit_transaction_with_streaming(host, payload, http_client)
                },
            )
            .await;

        resp
    }

    /// Construct and sign the base transaction for a method call.
    ///
    /// Snapshot the active account before signing so the wallet lock is
    /// released before any network I/O.
    async fn sign_and_construct_txn(
        &self,
        method_name: String,
        method_args: String,
        should_hide_args: bool,
    ) -> Result<(BaseTransaction, String, ExecuteArgs), anyhow::Error> {
        let contract_id = self.contract_id.clone();
        let weilpod_counter = contract_id.pod_counter()?;

        let args = ExecuteArgs {
            contract_address: self.contract_id.clone(),
            contract_method: Arc::new(method_name),
            contract_input_bytes: Some(Arc::new(method_args)),
            should_hide_args,
        };

        let nonce = current_time_millis() as usize;
        let (wallet, mut txn_header) = {
            let wallet = self.client.lock_wallet();
            let from_addr = Arc::new(wallet.get_address().to_string());
            let to_addr = from_addr.clone();
            let public_key_hex =
                hex::encode(wallet.get_public_key().to_sec1_point(false).as_bytes());
            let mut header =
                TransactionHeader::new(nonce, public_key_hex, from_addr, to_addr, weilpod_counter);
            // Stamp the wallet's active org before signing — org is part of
            // the digest, so this must happen ahead of `sign_execute_args`.
            header.set_org(wallet.org().map(OrgContext::from));
            (wallet.clone(), header)
        };

        let signature = if self.client.agent_id.is_some() {
            self.client
                .remote_sign(self.execute_payload(&txn_header, &args))
                .await?
        } else {
            self.sign_execute_args(&wallet, &txn_header, &args)?
        };

        txn_header.set_signature(signature.as_str());
        let base_txn = BaseTransaction::new(txn_header);

        Ok((base_txn, signature, args))
    }

    /// Canonicalize and **sign** the execute payload using the provided wallet.
    ///
    /// - Builds a stable, sorted representation by converting the JSON payload
    ///   to a `BTreeMap` (`value_to_btreemap`) before serialization.
    /// - Signs the resulting bytes with `secp256k1` ECDSA via [`wallet::Wallet::sign`].
    fn execute_payload(
        &self,
        txn_header: &TransactionHeader,
        args: &ExecuteArgs,
    ) -> serde_json::Value {
        let mut payload = json!({
            "nonce": txn_header.nonce,
            "from_addr": txn_header.from_addr,
            "to_addr": txn_header.to_addr,
            "salt": txn_header.salt,
            "user_txn": {
                "type": "SmartContractExecutor",
                "contract_address": args.contract_address,
                "contract_method": args.contract_method,
                "contract_input_bytes": args.contract_input_bytes,
                "should_hide_args": args.should_hide_args
            }
        });

        // `org` is included **only when present**, mirroring the node's
        // `compute_verify_digest_for_execute`. This conditionality is what
        // preserves compatibility: a wallet with no active org produces the
        // exact bytes it did before org existed, so transactions signed by
        // older clients still verify. Emitting `"org": null` unconditionally
        // would change the digest for every org-less transaction and break
        // them all at once.
        if let Some(org) = &txn_header.org {
            payload["org"] = json!(org);
        }

        payload
    }

    fn sign_execute_args(
        &self,
        wallet: &Wallet,
        txn_header: &TransactionHeader,
        args: &ExecuteArgs,
    ) -> anyhow::Result<String> {
        let json_payload_btreemap = value_to_btreemap(self.execute_payload(txn_header, args));
        let json_payload = serde_json::to_string(&json_payload_btreemap)?;
        wallet.sign(json_payload.as_bytes())
    }

    /// Common submission path for both normal and streaming executions.
    ///
    /// Accepts an API function (from [`PlatformApi`]) to perform the actual HTTP
    /// request. Concurrency is limited by the client's internal semaphore.
    async fn hit_api<R, T, F>(
        &self,
        signature: String,
        txn: &BaseTransaction,
        args: ExecuteArgs,
        is_non_blocking: bool,
        api: F,
    ) -> Result<R, anyhow::Error>
    where
        T: Future<Output = Result<R, anyhow::Error>>,
        F: Fn(SubmitTxnRequest, Client, String, bool) -> T,
    {
        // Re-encode the public key to ensure canonical on-wire format.
        let public_key = txn.header.parsed_public_key()?;
        let public_key = hex::encode(public_key.to_sec1_point(false).as_bytes());

        let payload = SubmitTxnRequest {
            transaction: Transaction {
                is_xpod: false,
                txn_header: TransactionHeader {
                    nonce: txn.header.nonce,
                    public_key,
                    from_addr: txn.header.from_addr.clone(),
                    to_addr: txn.header.to_addr.clone(),
                    signature: Some(signature),
                    weilpod_counter: txn.header.weilpod_counter,
                    creation_time: current_time_millis() as u64,
                    salt: txn.header.salt.clone(),
                    // Must be carried across verbatim: the signature covers
                    // this, so dropping it here would make the node recompute
                    // a different digest and reject the transaction.
                    org: txn.header.org.clone(),
                },
                verifier: Verifier {
                    ty: "DefaultVerifier".to_string(),
                },
                user_txn: UserTransaction {
                    ty: "SmartContractExecutor".to_string(),
                    contract_address: args.contract_address,
                    contract_method: args.contract_method,
                    contract_input_bytes: args.contract_input_bytes,
                    should_hide_args: args.should_hide_args,
                },
            },
        };

        let _permit = self.client.semaphore.acquire().await?;

        let result = api(
            payload,
            self.client.http_client.clone(),
            self.client.sentinel_host.clone(),
            is_non_blocking,
        )
        .await;

        drop(_permit);

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(status: TransactionStatus, txn_result: &str) -> TransactionResult {
        TransactionResult {
            status,
            txn_result: txn_result.to_string(),
            ..TransactionResult::default()
        }
    }

    #[test]
    fn successful_and_pending_transactions_pass() {
        assert!(
            ensure_succeeded("m", result(TransactionStatus::Finalized, r#"{"Ok":"1"}"#)).is_ok()
        );
        assert!(ensure_succeeded("m", result(TransactionStatus::InProgress, "")).is_ok());
    }

    #[test]
    fn failed_status_or_err_envelope_is_an_error() {
        assert!(ensure_succeeded("m", result(TransactionStatus::Failed, "rejected")).is_err());
        let err = ensure_succeeded(
            "m",
            result(
                TransactionStatus::Finalized,
                r#"{"Err":{"GenericError":"nope"}}"#,
            ),
        )
        .unwrap_err();
        assert!(err.to_string().contains("nope"));
    }
}
