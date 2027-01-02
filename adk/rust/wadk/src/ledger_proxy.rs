//! Cross-applet proxy for the platform **Ledger** applet.
//!
//! Generated from `weil-applets/ledger/ledger.widl` with
//! `widl generate ledger.widl cross-applet rust` (methods made `pub`).
//! Regenerate it when `ledger.widl` changes. The applet itself is still
//! called `Ledger`; `LedgerProxy` is the client stub other applets call it
//! through. Its address comes from `Runtime::applet_id_for_name("Ledger")`.

use anyhow::Result;
use serde::Serialize;

use crate::runtime::Runtime;

/// Client stub for the Ledger applet at `applet_id`.
#[derive(Debug)]
pub struct LedgerProxy {
    applet_id: String,
}

impl LedgerProxy {
    /// A stub that calls the Ledger applet at `applet_id`.
    pub fn new(applet_id: String) -> Self {
        LedgerProxy { applet_id }
    }
}

impl LedgerProxy {
    /// The balance of the calling token applet's `symbol` held by `addr`.
    pub fn balance_for(&self, addr: String, symbol: String) -> Result<u64> {
        #[derive(Debug, Serialize)]
        struct BalanceForArgs {
            addr: String,
            symbol: String,
        }

        let serialized_args = Some(serde_json::to_string(&BalanceForArgs { addr, symbol })?);

        let resp = Runtime::call_applet::<u64>(
            self.applet_id.to_string(),
            "balance_for".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    /// Every `(symbol, balance)` pair of the calling token applet held by `addr`.
    pub fn balances_for(&self, addr: String) -> Result<Vec<(String, u64)>> {
        #[derive(Debug, Serialize)]
        struct BalancesForArgs {
            addr: String,
        }

        let serialized_args = Some(serde_json::to_string(&BalancesForArgs { addr })?);

        let resp = Runtime::call_applet::<Vec<(String, u64)>>(
            self.applet_id.to_string(),
            "balances_for".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    /// Moves `amount` of `symbol` from `from_addr` to `to_addr`; fails if the balance is too small.
    pub fn transfer(&self, symbol: String, from_addr: String, to_addr: String, amount: u64) -> Result<()> {
        #[derive(Debug, Serialize)]
        struct TransferArgs {
            symbol: String,
            from_addr: String,
            to_addr: String,
            amount: u64,
        }

        let serialized_args = Some(serde_json::to_string(&TransferArgs { symbol, from_addr, to_addr, amount })?);

        let resp = Runtime::call_applet::<()>(
            self.applet_id.to_string(),
            "transfer".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    /// Adds `amount` of `symbol` to `to_addr`.
    pub fn mint(&self, symbol: String, to_addr: String, amount: u64) -> Result<()> {
        #[derive(Debug, Serialize)]
        struct MintArgs {
            symbol: String,
            to_addr: String,
            amount: u64,
        }

        let serialized_args = Some(serde_json::to_string(&MintArgs { symbol, to_addr, amount })?);

        let resp = Runtime::call_applet::<()>(
            self.applet_id.to_string(),
            "mint".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    /// Removes `amount` of `symbol` from `account`; fails if the balance is too small.
    pub fn burn(&self, symbol: String, account: String, amount: u64) -> Result<()> {
        #[derive(Debug, Serialize)]
        struct BurnArgs {
            symbol: String,
            account: String,
            amount: u64,
        }

        let serialized_args = Some(serde_json::to_string(&BurnArgs { symbol, account, amount })?);

        let resp = Runtime::call_applet::<()>(
            self.applet_id.to_string(),
            "burn".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }
}
