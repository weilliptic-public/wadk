//! # Fungible Token (FT) applet (Ledger-backed)
//!
//! Minimal ERC-20–style interface backed by the platform **Ledger** applet for
//! balances/transfers/mints, with an internal allowance map stored as
//! `"<owner>$<spender>" → amount`.
//!
//! ## Exposed capabilities
//! - Read token metadata: [`FungibleToken::name`], [`FungibleToken::symbol`],
//!   [`FungibleToken::total_supply`]
//! - Balance query via Ledger: [`FungibleToken::balance_for`]
//! - Direct transfer: [`FungibleToken::transfer`]
//! - Allowance workflow: [`FungibleToken::approve`], [`FungibleToken::allowance`],
//!   [`FungibleToken::transfer_from`]
//! - Minting (updates `total_supply` and calls Ledger): [`FungibleToken::mint`]
//! - Burning (updates `total_supply` and calls Ledger): [`FungibleToken::burn`]
//!
//! ## Access control
//! This is a building block, not a finished token: [`FungibleToken::mint`] and
//! [`FungibleToken::credit`] perform **no authorization**. The applet that
//! embeds `FungibleToken` must check who may call them (e.g. with
//! `#[secured_admin]`), or anyone can create supply.
//!
//! ## Storage
//! [`FungibleToken::new`] stores its allowance map under `WeilId(0)`. Use
//! [`FungibleToken::with_allowances_id`] when that id is taken by another
//! collection in your applet.

use crate::macros::WeilType;
use crate::{
    collections::{map::WeilMap, WeilId},
    ledger_proxy::LedgerProxy,
    runtime::Runtime,
};
use anyhow::{Error, Result};
use serde::{Deserialize, Serialize};

/// Persistent FT state and allowance table.
///
/// Balances are **not** stored here; they are maintained by the Ledger applet.
/// This applet keeps:
//  - token metadata (`name`, `symbol`)
//  - `total_supply` (mirrors mints)
//  - `allowances` as `"<owner>$<spender>" -> amount`
#[derive(Debug, Serialize, Deserialize, WeilType)]
pub struct FungibleToken {
    name: String,
    symbol: String,
    total_supply: u64,
    /// Allowances keyed by `"<owner>$<spender>"`.
    allowances: WeilMap<String, u64>,
}

impl FungibleToken {
    /// Create a new fungible token with zero `total_supply`, storing its
    /// allowance map under `WeilId(0)`.
    pub fn new(name: String, symbol: String) -> Self {
        Self::with_allowances_id(name, symbol, WeilId(0))
    }

    /// Like [`FungibleToken::new`], but stores the allowance map under
    /// `allowances_id`, which must not be used by any other collection.
    pub fn with_allowances_id(name: String, symbol: String, allowances_id: WeilId) -> Self {
        FungibleToken {
            name,
            symbol,
            total_supply: 0,
            allowances: WeilMap::new(allowances_id),
        }
    }

    /// Return the token's human-readable name.
    pub fn name(&self) -> String {
        self.name.clone()
    }

    /// Return the token's ticker/symbol (e.g., `"USDC"`).
    pub fn symbol(&self) -> String {
        self.symbol.clone()
    }

    /// Return the current total supply tracked by this applet.
    ///
    /// Note: This value is updated by [`Self::mint`]; transfers do not change it.
    pub fn total_supply(&self) -> u64 {
        self.total_supply
    }

    /// Return the balance for `addr` by delegating to the Ledger applet.
    pub fn balance_for(&self, addr: String) -> Result<u64> {
        LedgerProxy::new(Runtime::ledger_applet_id()).balance_for(addr, self.symbol())
    }

    /// Transfer `amount` tokens from the **caller** to `to_addr`.
    ///
    /// Delegates to [`LedgerProxy::transfer`].
    /// the amount should always be deducted from the
    /// initiator of the transfer, which is given by
    /// Runtime::origin
    pub fn transfer(&mut self, to_addr: String, amount: u64) -> Result<()> {
        LedgerProxy::new(Runtime::ledger_applet_id()).transfer(self.symbol(), Runtime::origin(), to_addr, amount)
    }

    /// Set/overwrite allowance for `spender` to `amount` for the **caller**.
    ///
    /// Stored locally in `allowances` as `"<owner>$<spender>" → amount`.
    pub fn approve(&mut self, spender: String, amount: u64) -> Result<()> {
        let key = format!("{}${}", Runtime::sender(), spender);
        self.allowances.insert(key, amount).map_err(Error::msg)
    }

    /// Mint `amount` new tokens to the **caller**.
    ///
    /// Increments `total_supply` and calls [`LedgerProxy::mint`] for accounting.
    /// Performs no authorization; see the module docs.
    ///
    /// # Errors
    /// If `total_supply` would overflow `u64`, or the Ledger mint fails.
    pub fn mint(&mut self, amount: u64) -> Result<()> {
        self.credit(Runtime::sender(), amount)
    }

    /// Credit `amount` new tokens to the **recipient**.
    ///
    /// Intended for stablecoin-like settings. Performs no authorization; see
    /// the module docs.
    ///
    /// # Errors
    /// If `total_supply` would overflow `u64`, or the Ledger mint fails.
    pub fn credit(&mut self, recipient: String, amount: u64) -> Result<()> {
        let total_supply = self
            .total_supply
            .checked_add(amount)
            .ok_or_else(|| Error::msg("minting would overflow the total supply"))?;

        LedgerProxy::new(Runtime::ledger_applet_id()).mint(self.symbol(), recipient, amount)?;
        self.total_supply = total_supply;

        Ok(())
    }

    /// Burn `amount` tokens from the **caller**.
    ///
    /// Delegates to [`LedgerProxy::burn`]. The caller’s balance must be at least `amount`;
    /// otherwise an error is returned and no state change occurs.
    ///
    /// # Arguments
    /// * `amount` — number of tokens to burn from the caller
    ///
    /// # Errors
    /// Returns an error if the caller’s balance cannot be read or is less than
    /// `amount`, or if the Ledger burn call fails.
    pub fn burn(&mut self, amount: u64) -> Result<()> {
        let current_balance = self.balance_for(Runtime::sender())?;
        if current_balance < amount {
            //cannot burn
            return Err(Error::msg(format!(
                "Balance of account `{}` is `{}`, which is less than burn amount requested for`{}`",
                Runtime::sender(),
                current_balance,
                amount
            )));
        }

        LedgerProxy::new(Runtime::ledger_applet_id()).burn(self.symbol(), Runtime::sender(), amount)?;
        // Supply minted before `total_supply` was tracked can make this
        // smaller than the amount burned; never wrap below zero.
        self.total_supply = self.total_supply.saturating_sub(amount);

        Ok(())
    }

    /// Transfer `amount` from `from_addr` to `to_addr` using the caller’s allowance.
    ///
    /// Checks `allowances["<from_addr>$<caller>"] >= amount`, then calls
    /// [`LedgerProxy::transfer`], and finally debits the allowance.
    ///
    /// # Errors
    /// - If allowance is missing or insufficient.
    /// - If the Ledger transfer fails.
    pub fn transfer_from(&mut self, from_addr: String, to_addr: String, amount: u64) -> Result<()> {
        let key = format!("{}${}", from_addr, Runtime::sender());
        let balance = self.allowances.get(&key).unwrap_or_default();

        if balance < amount {
            return Err(Error::msg(format!(
                "allowance balance of sender `{}` is `{}`, which is less than amount transfer request from `{}`",
                Runtime::sender(),
                balance,
                from_addr
            )));
        };

        LedgerProxy::new(Runtime::ledger_applet_id()).transfer(self.symbol(), from_addr, to_addr, amount)?;

        self.allowances
            .insert(key, balance - amount)
            .map_err(Error::msg)?;

        Ok(())
    }

    /// Read the current allowance set by `owner` for `spender`.
    ///
    /// Returns `0` if no entry exists.
    pub fn allowance(&self, owner: String, spender: String) -> u64 {
        let key = format!("{}${}", owner, spender);
        self.allowances.get(&key).unwrap_or_default()
    }
}
