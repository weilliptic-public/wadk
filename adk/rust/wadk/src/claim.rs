//! Claims issued by a Gazette about a wallet.

use serde::{Deserialize, Serialize};

/// An attestation that `issuer` makes about `wallet_addr` in `org`.
#[derive(Serialize, Deserialize, Debug)]
pub struct AttestInfo {
    /// Organization the claim belongs to.
    pub org: String,
    /// Wallet the claim is about.
    pub wallet_addr: String,
    /// Who issued the claim.
    pub issuer: String,
    /// The claim itself.
    pub claim_data: String,
    /// The issuer's signature over the claim.
    pub signature: String,
}
