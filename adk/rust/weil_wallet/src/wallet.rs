//! # Wallet primitives for WeilChain
//!
//! This module provides types to work with single or multiple WeilChain accounts:
//! - [`Account`] — a secp256k1 keypair with an associated address.
//! - [`Wallet`] — multi-account wallet loaded from a `wallet.wc` file, with
//!   account switching via [`SelectedAccount`].
//!
//! ## Address format
//! All account addresses are 72-char hex strings minted by the sentinel server
//! (embeds an obfuscated `weilpod_counter`). Addresses cannot be derived from
//! the private key alone.
//!
//! ## Usage
//! ```no_run
//! use weil_wallet::wallet::{Wallet, SelectedAccount};
//!
//! let mut wallet = Wallet::from_wallet_file("wallet.wc").unwrap();
//! wallet.set_index(&SelectedAccount::Derived(1)).unwrap();
//! ```

use crate::constants::SENTINEL_HOST;
use crate::utils::hash_sha256;
use bip32::{ChildNumber, ExtendedPrivateKey};
use k256::ecdsa::{signature::hazmat::PrehashSigner, Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs::File, io::Read, path::Path, str::FromStr};
use zeroize::{Zeroize, Zeroizing};

// ── Organization info ─────────────────────────────────────────────────────────

/// Organization membership linked via `wallet link-org`.
/// Used for v1 wallet files (backward compat) and as the public return type.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OrgInfo {
    /// Organization name.
    pub name: String,
    /// Subgroup within the organization, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subgroup: Option<String>,
    /// Key purpose recorded for v1 wallet files; empty for v2 memberships.
    #[serde(default)]
    pub purpose: String,
}

/// v2 org membership — no purpose (resolved at runtime).
#[derive(Debug, Clone, Deserialize)]
struct OrgMembershipV2 {
    org: String,
    #[serde(default)]
    subgroup: String,
}

// ── Wallet file format ────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct WalletFile {
    #[allow(dead_code)]
    version: u32,
    #[serde(rename = "type")]
    file_type: String,
    xprv: String,
    #[allow(dead_code)]
    home_region: String,
    #[serde(default = "default_wallet_selected_account")]
    selected_account: WalletSelectedAccount,
    derived_accounts: Vec<WalletDerivedAccountEntry>,
    external_accounts: Vec<WalletExternalAccountEntry>,
    /// v1 format: single org
    #[serde(default)]
    org: Option<OrgInfo>,
    /// v2 format: multiple orgs (no purpose)
    #[serde(default)]
    orgs: Vec<OrgMembershipV2>,
    #[serde(default)]
    active_org: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct WalletSelectedAccount {
    #[serde(alias = "type", alias = "account_type")]
    account_type: String,
    index: u32,
}

fn default_wallet_selected_account() -> WalletSelectedAccount {
    WalletSelectedAccount {
        account_type: "derived".to_string(),
        index: 0,
    }
}

#[derive(Debug, Deserialize)]
struct WalletDerivedAccountEntry {
    index: u32,
    public_key: String,
    account_address: String,
    #[serde(default)]
    orgs: Vec<OrgMembershipV2>,
    #[serde(default)]
    active_org: Option<usize>,
}

#[derive(Deserialize)]
struct WalletExternalAccountEntry {
    #[allow(dead_code)]
    index: u32,
    secret_key: String,
    account_address: String,
    #[serde(default)]
    orgs: Vec<OrgMembershipV2>,
    #[serde(default)]
    active_org: Option<usize>,
}

// ── SelectedAccount ───────────────────────────────────────────────────────────

/// Identifies which account in the wallet is currently active.
#[derive(Debug, Clone, Serialize)]
pub enum SelectedAccount {
    /// A BIP32 HD-derived account at the given index in `derived_accounts`.
    Derived(usize),
    /// An externally imported account at the given index in `added_accounts`.
    External(usize),
}

impl std::fmt::Display for SelectedAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SelectedAccount::Derived(i) => write!(f, "Derived Account {}", i),
            SelectedAccount::External(i) => write!(f, "External Account {}", i),
        }
    }
}

// ── Account ───────────────────────────────────────────────────────────────────

/// A single WeilChain account: secp256k1 keypair + address.
///
/// The address is a sentinel-minted 72-char hex string.
#[derive(Clone)]
pub struct Account {
    secret_key: Option<SigningKey>,
    public_key: VerifyingKey,
    account_address: String,
}

// Key material must not outlive its use: secret-bearing structs wipe it on
// drop, and none of them print it in `Debug`.

impl Drop for WalletFile {
    fn drop(&mut self) {
        self.xprv.zeroize();
    }
}

impl Drop for WalletExternalAccountEntry {
    fn drop(&mut self) {
        self.secret_key.zeroize();
    }
}

impl std::fmt::Debug for Wallet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wallet")
            .field("derived_accounts", &self.derived_accounts)
            .field("added_accounts", &self.added_accounts)
            .field("current_account_index", &self.current_account_index)
            .field("org", &self.org)
            .field("is_agent_identity", &self.wallet_file.is_some())
            .finish()
    }
}

// `Account` needs no `Drop`: `SigningKey` zeroizes itself when dropped.

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field(
                "secret_key",
                &self.secret_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "public_key",
                &hex::encode(self.public_key.to_sec1_point(true).as_bytes()),
            )
            .field("account_address", &self.account_address)
            .finish()
    }
}

impl Account {
    fn from_secret_bytes_and_address(secret_bytes: &[u8], address: String) -> anyhow::Result<Self> {
        let secret_key = SigningKey::from_slice(secret_bytes)
            .map_err(|e| anyhow::anyhow!("invalid secret key: {}", e))?;
        Ok(Self::from_signing_key(secret_key, address))
    }

    fn from_signing_key(secret_key: SigningKey, address: String) -> Self {
        Account {
            public_key: *secret_key.verifying_key(),
            secret_key: Some(secret_key),
            account_address: address,
        }
    }

    /// Construct a [`Account`] from a hex-encoded secp256k1
    /// public key.
    ///
    /// `pk_hex` is decoded into raw SEC1 point bytes and parsed by `secp256k1`;                                                                      
    /// both the compressed (33-byte) and uncompressed (65-byte) encodings are                                                                        
    /// accepted.
    ///
    /// # Why this exists
    /// Wallets loaded through [`Wallet::from_identity`] have masked xprv: So
    /// we have only public keys and cant derive the secret keys from
    /// masked xprv. Accounts built here therefore hold `secret_key: None` and
    /// cannot sign locally — [`Account::get_secret_key`] returns an error for
    /// them, and signing must be routed through Sentinel (remote signing).
    fn from_public_key_hex(pk_hex: &str, address: String) -> anyhow::Result<Self> {
        let pk_bytes =
            hex::decode(pk_hex).map_err(|e| anyhow::anyhow!("invalid public_key hex: {}", e))?;
        let public_key = VerifyingKey::from_sec1_bytes(&pk_bytes)
            .map_err(|e| anyhow::anyhow!("invalid public key: {}", e))?;
        Ok(Account {
            secret_key: None,
            public_key,
            account_address: address,
        })
    }

    /// Return the secp256k1 public key of this account.
    pub fn get_public_key(&self) -> VerifyingKey {
        self.public_key
    }

    /// Return the sentinel-minted address of this account.
    pub fn get_address(&self) -> &str {
        &self.account_address
    }

    /// Returns the account's secp256k1 secret key.
    ///
    /// # Errors
    /// Agent identity accounts are public-only (they sign remotely) and have no
    /// local secret key.
    pub fn get_secret_key(&self) -> anyhow::Result<&SigningKey> {
        self.secret_key.as_ref().ok_or_else(|| {
            anyhow::anyhow!("account has no local secret key; it must be signed remotely")
        })
    }

    /// Signs `buf` with ECDSA over secp256k1 (SHA-256 hashed). Returns the
    /// hex-encoded 64-byte compact signature.
    pub fn sign(&self, buf: &[u8]) -> anyhow::Result<String> {
        sign_sha256(self.get_secret_key()?, buf)
    }
}

// ── Wallet ────────────────────────────────────────────────────────────────────

/// Multi-account secp256k1 wallet for the **WeilChain** platform.
///
/// Loaded from a `wallet.wc` file. Holds derived accounts (HD-derived from
/// the stored `xprv`) and external accounts (imported with their own secret
/// keys). All signing and address operations act on the currently selected
/// account.
#[derive(Clone)]
pub struct Wallet {
    derived_accounts: Vec<Account>,
    added_accounts: Vec<Account>,
    current_account_index: SelectedAccount,
    org: Option<OrgInfo>,
    wallet_file: Option<Value>,
}

impl Wallet {
    // ── Constructor ──────────────────────────────────────────────────────────

    /// Load a [`Wallet`] from a `wallet.wc` file.
    ///
    /// Derived account secret keys are re-derived from the stored `xprv`.
    /// External account secret keys are read directly from the file.
    /// The active account is set from the `selected_account` field (defaults
    /// to the first derived account when absent).
    pub fn from_wallet_file<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let mut fs = File::open(&path)?;
        let mut buf = Zeroizing::new(String::new());
        fs.read_to_string(&mut buf)?;

        let wf: WalletFile = serde_json::from_str(&buf)?;
        if wf.file_type != "wallet" {
            anyhow::bail!("expected file type 'wallet', got '{}'", wf.file_type);
        }
        if wf.derived_accounts.is_empty() && wf.external_accounts.is_empty() {
            anyhow::bail!("wallet file contains no accounts");
        }

        let master = parse_xprv_with_path_fallback(&wf.xprv, &wf.derived_accounts)?;

        let mut derived_accounts: Vec<Account> = Vec::new();
        for entry in &wf.derived_accounts {
            let sk = derive_child_secret(&master, entry.index as usize)?;
            derived_accounts.push(Account::from_signing_key(sk, entry.account_address.clone()));
        }

        let mut added_accounts: Vec<Account> = Vec::new();
        for entry in &wf.external_accounts {
            let bytes = Zeroizing::new(hex::decode(&entry.secret_key)?);
            added_accounts.push(Account::from_secret_bytes_and_address(
                &bytes,
                entry.account_address.clone(),
            )?);
        }

        let current_account_index = match wf.selected_account.account_type.as_str() {
            "external" => {
                let idx = wf.selected_account.index as usize;
                if idx >= added_accounts.len() {
                    anyhow::bail!(
                        "selected external account index {} out of bounds (have {})",
                        idx,
                        added_accounts.len()
                    );
                }
                SelectedAccount::External(idx)
            }
            _ => {
                let idx = wf.selected_account.index as usize;
                if idx >= derived_accounts.len() {
                    anyhow::bail!(
                        "selected derived account index {} out of bounds (have {})",
                        idx,
                        derived_accounts.len()
                    );
                }
                SelectedAccount::Derived(idx)
            }
        };

        // Resolve org from the selected account's per-account orgs[],
        // then fall back to top-level orgs[], then v1 org field.
        let selected_idx = wf.selected_account.index as usize;
        let selected_type = wf.selected_account.account_type.as_str();

        let (account_orgs, account_active_org) = match selected_type {
            "external" => {
                let entry = wf.external_accounts.get(selected_idx);
                (
                    entry.map(|e| &e.orgs).cloned().unwrap_or_default(),
                    entry.and_then(|e| e.active_org),
                )
            }
            _ => {
                let entry = wf.derived_accounts.get(selected_idx);
                (
                    entry.map(|e| &e.orgs).cloned().unwrap_or_default(),
                    entry.and_then(|e| e.active_org),
                )
            }
        };

        let org = if !account_orgs.is_empty() {
            // Per-account v2 orgs (preferred)
            let idx = account_active_org.unwrap_or(0);
            account_orgs.get(idx).map(|m| OrgInfo {
                name: m.org.clone(),
                subgroup: if m.subgroup.is_empty() {
                    None
                } else {
                    Some(m.subgroup.clone())
                },
                purpose: String::new(),
            })
        } else if !wf.orgs.is_empty() {
            // Top-level v2 orgs (fallback for CLI wallet exports)
            let idx = wf.active_org.unwrap_or(0);
            wf.orgs.get(idx).map(|m| OrgInfo {
                name: m.org.clone(),
                subgroup: if m.subgroup.is_empty() {
                    None
                } else {
                    Some(m.subgroup.clone())
                },
                purpose: String::new(),
            })
        } else {
            // v1 single org field
            wf.org.clone()
        };

        Ok(Self {
            derived_accounts,
            added_accounts,
            current_account_index,
            org,
            wallet_file: None,
        })
    }

    /// Load a [`Wallet`] using an agent identity.
    ///
    /// Fetches the wallet JSON from the sentinel `/get_agent_wallet` endpoint,
    /// then parses and constructs the wallet.
    pub async fn from_identity(
        identity: &str,
        secret_key: &str,
        sentinel_host: Option<String>,
    ) -> anyhow::Result<Self> {
        let wallet_json =
            Self::get_agent_wallet(identity, secret_key, false, sentinel_host).await?;
        let wf: Value = serde_json::from_str(&wallet_json)
            .map_err(|e| anyhow::anyhow!("failed to parse wallet JSON from sentinel: {}", e))?;

        let derived_account_values: Vec<&Value> = wf
            .get("derived_accounts")
            .and_then(Value::as_array)
            .map(|v| v.iter().collect())
            .unwrap_or_default();

        let derived_accounts: Vec<Account> = derived_account_values
            .iter()
            .map(|entry| {
                let addr = entry
                    .get("account_address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let pk = entry
                    .get("public_key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow::anyhow!("derived account missing public_key"))?;
                Account::from_public_key_hex(pk, addr)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let added_accounts: Vec<Account> = wf
            .get("external_accounts")
            .and_then(Value::as_array)
            .map(|v| v.iter())
            .into_iter()
            .flatten()
            .map(|entry| {
                let addr = entry
                    .get("account_address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let sk = entry
                    .get("secret_key")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let sk = Zeroizing::new(sk);
                let secret_bytes = Zeroizing::new(
                    hex::decode(sk.as_str())
                        .map_err(|e| anyhow::anyhow!("invalid external secret_key hex: {}", e))?,
                );
                Account::from_secret_bytes_and_address(&secret_bytes, addr)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let orginfo = derived_account_values.first().and_then(|v| {
            let idx = v.get("active_org").and_then(Value::as_u64).unwrap_or(0) as usize;
            let orgs = v.get("orgs").and_then(Value::as_array)?;
            let m = orgs.get(idx)?;

            Some(OrgInfo {
                name: m.get("org")?.as_str()?.to_string(),
                subgroup: m
                    .get("subgroup")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from),
                purpose: String::new(),
            })
        });

        let sel: WalletSelectedAccount = wf
            .get("selected_account")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or(WalletSelectedAccount {
                account_type: "derived".into(),
                index: 0,
            });

        let idx = sel.index as usize;
        let current_account_index = match sel.account_type.as_str() {
            "external" if idx < added_accounts.len() => SelectedAccount::External(idx),
            "derived" if idx < derived_accounts.len() => SelectedAccount::Derived(idx),
            _ => SelectedAccount::Derived(0),
        };

        Ok(Self {
            derived_accounts,
            added_accounts,
            current_account_index,
            org: orginfo,
            wallet_file: Some(wf),
        })
    }

    /// Fetch the wallet JSON for an agent identity from sentinel.
    ///
    /// Requests a signed challenge, signs it with the agent auth private key,
    /// then POSTs `{ identity, challenge, signature, unmasked }` to
    /// `/get_agent_wallet`. The endpoint returns either a JSON string (the
    /// wallet file contents) or an error object. Non-JSON responses are treated
    /// as error messages.
    async fn get_agent_wallet(
        identity: &str,
        secret_key: &str,
        unmasked: bool,
        sentinel_host: Option<String>,
    ) -> anyhow::Result<String> {
        let sentinel_host = sentinel_host.unwrap_or_else(|| SENTINEL_HOST.to_string());
        let client = reqwest::Client::builder()
            .connect_timeout(crate::constants::CONNECT_TIMEOUT)
            .build()?;
        let challenge = Self::get_agent_wallet_challenge(identity, &sentinel_host, &client).await?;
        let signature = Self::sign_agent_wallet_challenge(secret_key, identity, &challenge)?;
        let payload = serde_json::json!({
            "identity": identity,
            "challenge": challenge,
            "signature": signature,
            "unmasked": unmasked,
        });
        let url = format!("{}/get_agent_wallet", sentinel_host);

        let resp = client
            .post(&url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("agent wallet lookup request failed: {}", e))?;

        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow::anyhow!("failed to read agent wallet response: {}", e))?;

        let result: Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(_) if body.trim().is_empty() => {
                anyhow::bail!("agent wallet not found for identity")
            }
            Err(_) => anyhow::bail!("agent wallet lookup failed: {}", body.trim()),
        };

        if !status.is_success() {
            anyhow::bail!("agent wallet lookup failed: HTTP {} {}", status, result);
        }

        // Sentinel may return the wallet double-encoded as a JSON string or as
        // a direct JSON object; normalize both to the wallet JSON text.
        let wallet_json = match &result {
            Value::String(s) => s.trim().to_string(),
            Value::Object(_) => serde_json::to_string(&result)?,
            other => anyhow::bail!(
                "agent wallet lookup failed: unexpected response: {:?}",
                other
            ),
        };

        if wallet_json.is_empty() {
            anyhow::bail!("agent wallet not found for identity");
        }

        Ok(wallet_json)
    }

    /// Requests a fresh challenge bound to an agent identity.
    ///
    /// The challenge is short-lived and must be signed before the wallet lookup
    /// request. It prevents replay of a previously observed signature.
    async fn get_agent_wallet_challenge(
        identity: &str,
        sentinel_host: &str,
        client: &reqwest::Client,
    ) -> anyhow::Result<String> {
        let url = format!("{}/get_agent_wallet_challenge", sentinel_host);
        let resp = client
            .post(&url)
            .json(&serde_json::json!({ "identity": identity }))
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("agent wallet challenge request failed: {}", e))?;

        let status = resp.status();
        let body = resp.text().await.map_err(|e| {
            anyhow::anyhow!("failed to read agent wallet challenge response: {}", e)
        })?;

        let result: Value = serde_json::from_str(&body)
            .map_err(|_| anyhow::anyhow!("agent wallet challenge failed: {}", body.trim()))?;
        if !status.is_success() {
            anyhow::bail!("agent wallet challenge failed: HTTP {} {}", status, result);
        }

        result
            .get("challenge")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow::anyhow!("agent wallet challenge response missing challenge"))
    }

    /// Signs the Sentinel wallet-recovery challenge with the agent auth key.
    ///
    /// The signed message is domain-separated as
    /// `WEIL-GETID-V1 || identity || challenge`, using length-prefixed fields.
    /// This prevents the signature from being replayed for another identity or
    /// another protocol that accepts raw challenge signatures.
    fn sign_agent_wallet_challenge(
        secret_key: &str,
        identity: &str,
        challenge: &str,
    ) -> anyhow::Result<String> {
        let secret_bytes = Zeroizing::new(
            hex::decode(secret_key.trim())
                .map_err(|e| anyhow::anyhow!("invalid agent auth secret key hex: {}", e))?,
        );
        let secret_key = SigningKey::from_slice(&secret_bytes)
            .map_err(|e| anyhow::anyhow!("invalid agent auth secret key: {}", e))?;
        let signed_message =
            Self::encode_fields(&[b"WEIL-GETID-V1", identity.as_bytes(), challenge.as_bytes()]);
        sign_sha256(&secret_key, &signed_message)
    }

    /// Encodes variable-length fields as 4-byte big-endian length plus bytes.
    ///
    /// This mirrors Sentinel's challenge-signature encoding so the same digest
    /// is verified server-side.
    fn encode_fields(fields: &[&[u8]]) -> Vec<u8> {
        let total_len = fields.iter().map(|field| 4 + field.len()).sum();
        let mut encoded = Vec::with_capacity(total_len);
        for field in fields {
            encoded.extend_from_slice(&(field.len() as u32).to_be_bytes());
            encoded.extend_from_slice(field);
        }
        encoded
    }
    // ── Account management ────────────────────────────────────────────────────

    /// Switch the active account.
    ///
    /// Returns an error if the index is out of bounds for the target list.
    pub fn set_index(&mut self, selected: &SelectedAccount) -> anyhow::Result<()> {
        match selected {
            SelectedAccount::Derived(index) => {
                if *index < self.derived_accounts.len() {
                    self.current_account_index = selected.clone();
                    Ok(())
                } else {
                    anyhow::bail!(
                        "derived account index {} out of bounds (have {} derived account(s))",
                        index,
                        self.derived_accounts.len()
                    )
                }
            }
            SelectedAccount::External(index) => {
                if *index < self.added_accounts.len() {
                    self.current_account_index = selected.clone();
                    Ok(())
                } else {
                    anyhow::bail!(
                        "external account index {} out of bounds (have {} external account(s))",
                        index,
                        self.added_accounts.len()
                    )
                }
            }
        }
    }

    // ── Accessors ─────────────────────────────────────────────────────────────

    /// Return the secp256k1 public key of the currently selected account.
    pub fn get_public_key(&self) -> VerifyingKey {
        self.current_account().get_public_key()
    }

    /// Return the address of the currently selected account.
    pub fn get_address(&self) -> &str {
        self.current_account().get_address()
    }

    /// Return the number of derived accounts.
    pub fn derived_account_count(&self) -> usize {
        self.derived_accounts.len()
    }

    /// Return the number of externally added accounts.
    pub fn external_account_count(&self) -> usize {
        self.added_accounts.len()
    }

    /// Return the currently selected account index.
    pub fn current_account_index(&self) -> &SelectedAccount {
        &self.current_account_index
    }

    /// Return the org info if this wallet has a linked organization.
    pub fn org(&self) -> Option<&OrgInfo> {
        self.org.as_ref()
    }

    /// Sign `buf` with the currently selected account using **ECDSA over secp256k1**.
    ///
    /// The message is first hashed with **SHA-256**, then signed. Returns the
    /// hex-encoded compact (64-byte) signature.
    pub fn sign(&self, buf: &[u8]) -> anyhow::Result<String> {
        self.current_account().sign(buf)
    }

    /// Signs a canonical JSON payload via Sentinel's `/sign_payload` endpoint.
    ///
    /// Used by agent identity wallets, which hold no local secret key. Sends the
    /// payload and the masked wallet file; returns the hex signature. Errors if
    /// the wallet was not created from an identity, or on a non-2xx /
    /// signature-less response.
    pub(crate) async fn remote_sign(
        &self,
        buf: &Value,
        sentinel_host: &str,
        client: &reqwest::Client,
    ) -> anyhow::Result<String> {
        let url = format!("{}/sign_payload", sentinel_host);
        let wallet_file = self
            .wallet_file
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("remote signing requires an agent identity wallet"))?;
        let body = serde_json::json!({ "payload": buf, "wallet": wallet_file });

        let resp = client.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("sign_payload failed: HTTP {} {}", status, text);
        }
        let data: serde_json::Value = resp.json().await?;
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

    fn current_account(&self) -> &Account {
        match self.current_account_index {
            SelectedAccount::Derived(i) => &self.derived_accounts[i],
            SelectedAccount::External(i) => &self.added_accounts[i],
        }
    }
}

// ── helpers ───────────────────────────────────────────────────────────────────

/// SHA-256 hashes `buf` and signs the digest with ECDSA over secp256k1
/// (RFC 6979 nonces, low-S). Returns the hex-encoded 64-byte `r || s`.
fn sign_sha256(secret_key: &SigningKey, buf: &[u8]) -> anyhow::Result<String> {
    let signature: Signature = secret_key
        .sign_prehash(&hash_sha256(buf))
        .map_err(|e| anyhow::anyhow!("signing failed: {}", e))?;
    Ok(hex::encode(signature.to_bytes()))
}

/// Derive the secret key for child `index` from `master`.
fn derive_child_secret(
    master: &ExtendedPrivateKey<SigningKey>,
    index: usize,
) -> anyhow::Result<SigningKey> {
    let child_num = ChildNumber::new(index as u32, false)
        .map_err(|e| anyhow::anyhow!("invalid child number {}: {}", index, e))?;
    let child_xprv = master
        .derive_child(child_num)
        .map_err(|e| anyhow::anyhow!("derive_child({}) failed: {}", index, e))?;
    Ok(child_xprv.private_key().clone())
}

/// Parse the `xprv` string from a wallet file, applying the BIP44 path
/// `m/44'/9345'/0'/0` when the stored key is a root key rather than an
/// already-derived account-level key.
///
/// Detection: derive child 0 and compare the resulting compressed public key
/// against the first derived account's stored `public_key`. If they match the
/// xprv is already at the account level; otherwise traverse the full path first.
fn parse_xprv_with_path_fallback(
    xprv_str: &str,
    derived_accounts: &[WalletDerivedAccountEntry],
) -> anyhow::Result<ExtendedPrivateKey<SigningKey>> {
    let parsed = ExtendedPrivateKey::from_str(xprv_str)
        .map_err(|e| anyhow::anyhow!("could not parse xprv: {}", e))?;

    if let Some(first) = derived_accounts.first() {
        let sk_direct = derive_child_secret(&parsed, first.index as usize)?;
        let pk_direct_hex = hex::encode(sk_direct.verifying_key().to_sec1_point(true).as_bytes());

        if pk_direct_hex == first.public_key {
            return Ok(parsed);
        }

        // Root xprv — traverse m/44'/9345'/0'/0 first.
        let path: [ChildNumber; 4] = [
            ChildNumber::new(44, true)?,
            ChildNumber::new(9345, true)?,
            ChildNumber::new(0, true)?,
            ChildNumber::new(0, false)?,
        ];
        let mut key = parsed;
        for child in &path {
            key = key
                .derive_child(*child)
                .map_err(|e| anyhow::anyhow!("BIP44 path derivation failed: {}", e))?;
        }
        Ok(key)
    } else {
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k256::ecdsa::signature::hazmat::PrehashVerifier;

    const SECRET_HEX: &str = "0101010101010101010101010101010101010101010101010101010101010101";

    fn account() -> Account {
        Account::from_secret_bytes_and_address(&hex::decode(SECRET_HEX).unwrap(), "addr".into())
            .unwrap()
    }

    /// Writes a wallet file with one derived account (from an account-level
    /// xprv) and one external account, returning its path.
    fn wallet_file(selected: &str) -> std::path::PathBuf {
        let master =
            ExtendedPrivateKey::<bip32::secp256k1::ecdsa::SigningKey>::new(&[7u8; 64]).unwrap();
        let child0 = derive_child_secret(&master, 0).unwrap();
        let pk0 = hex::encode(child0.verifying_key().to_sec1_point(true).as_bytes());
        let json = serde_json::json!({
            "version": 2,
            "type": "wallet",
            "xprv": master.to_extended_key(bip32::Prefix::XPRV).to_string(),
            "home_region": "test",
            "selected_account": { "type": selected, "index": 0 },
            "derived_accounts": [{
                "index": 0,
                "public_key": pk0,
                "account_address": "derived-0",
                "orgs": [{ "org": "weil", "subgroup": "engg" }],
                "active_org": 0
            }],
            "external_accounts": [{
                "index": 0,
                "secret_key": SECRET_HEX,
                "account_address": "external-0"
            }]
        });
        let path = std::env::temp_dir().join(format!(
            "weil-wallet-test-{}-{}.wc",
            std::process::id(),
            selected
        ));
        std::fs::write(&path, json.to_string()).unwrap();
        path
    }

    #[test]
    fn signature_verifies_against_the_account_public_key() {
        let account = account();
        let payload = br#"{"a":1,"b":2}"#;
        let sig_hex = account.sign(payload).unwrap();

        let sig = Signature::from_slice(&hex::decode(&sig_hex).unwrap()).unwrap();
        assert!(account
            .get_public_key()
            .verify_prehash(&hash_sha256(payload), &sig)
            .is_ok());
        // RFC 6979 signing is deterministic.
        assert_eq!(account.sign(payload).unwrap(), sig_hex);
    }

    /// Known-answer test: these values were produced by `libsecp256k1`, which
    /// signed transactions before the move to `k256`. Signatures and public
    /// keys must stay byte-identical, or nodes reject what this crate signs.
    #[test]
    fn signatures_match_the_previous_libsecp256k1_output() {
        let account = account();
        assert_eq!(
            account.sign(br#"{"a":1,"b":2}"#).unwrap(),
            "1e0d7635f20099072cfcda2bc13011099c4d1bc33662469743e5fa1eb5cc5578\
             64a6bccf8b22bf70b0ed1c91b2565213c0bee36d00009de796d11a49737b4ad8"
        );
        assert_eq!(
            hex::encode(account.get_public_key().to_sec1_point(false).as_bytes()),
            "041b84c5567b126440995d3ed5aaba0565d71e1834604819ff9c17f5e9d5dd078f\
             70beaf8f588b541507fed6a642c5ab42dfdf8120a7f639de5122d47a69a8e8d1"
        );
    }

    #[test]
    fn public_only_account_errors_instead_of_panicking() {
        let pk = hex::encode(account().get_public_key().to_sec1_point(true).as_bytes());
        let public_only = Account::from_public_key_hex(&pk, "addr".into()).unwrap();
        assert!(public_only.sign(b"payload").is_err());
    }

    #[test]
    fn debug_output_never_contains_the_secret_key() {
        let rendered = format!("{:?}", account());
        assert!(!rendered.contains(SECRET_HEX));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn loads_derived_and_external_accounts_from_a_wallet_file() {
        let path = wallet_file("derived");
        let mut wallet = Wallet::from_wallet_file(&path).unwrap();
        assert_eq!(wallet.get_address(), "derived-0");
        let org = wallet.org().unwrap();
        assert_eq!(
            (org.name.as_str(), org.subgroup.as_deref()),
            ("weil", Some("engg"))
        );

        wallet.set_index(&SelectedAccount::External(0)).unwrap();
        assert_eq!(wallet.get_address(), "external-0");
        assert!(wallet.set_index(&SelectedAccount::External(5)).is_err());
        std::fs::remove_file(path).unwrap();

        let path = wallet_file("external");
        let wallet = Wallet::from_wallet_file(&path).unwrap();
        assert_eq!(wallet.get_address(), "external-0");
        std::fs::remove_file(path).unwrap();
    }
}
