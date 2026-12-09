//! A minimal WeilChain applet: a counter that anyone can read and increment.
//!
//! Build it with:
//!
//! ```sh
//! cargo build -p weil-rs --example counter --target wasm32-unknown-unknown --release
//! ```
//!
//! The resulting `counter.wasm` exports `init`, `get`, `increment` and `reset`
//! and can be deployed with the Weil CLI.

use serde::{Deserialize, Serialize};
use weil_macros::{constructor, mutate, query, smart_contract, WeilType};
use weil_rs::runtime::Runtime;

#[derive(Serialize, Deserialize, WeilType)]
pub struct Counter {
    count: u64,
    owner: String,
}

#[smart_contract]
impl Counter {
    #[constructor]
    pub fn new(start: u64) -> Result<Self, String> {
        Ok(Counter {
            count: start,
            owner: Runtime::sender(),
        })
    }

    #[query]
    pub fn get(&self) -> u64 {
        self.count
    }

    #[mutate]
    pub fn increment(&mut self, by: u64) -> Result<u64, String> {
        self.count = self
            .count
            .checked_add(by)
            .ok_or_else(|| "counter overflow".to_string())?;
        Ok(self.count)
    }

    #[mutate]
    pub fn reset(&mut self) -> Result<(), String> {
        if Runtime::sender() != self.owner {
            return Err("only the owner can reset the counter".to_string());
        }
        self.count = 0;
        Ok(())
    }
}
