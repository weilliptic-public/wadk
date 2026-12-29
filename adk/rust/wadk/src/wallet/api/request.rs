use crate::wallet::{applet::AppletId, transaction::TransactionHeader};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Verifier {
    #[serde(rename = "type")]
    pub ty: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct UserTransaction {
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(rename = "contract_address")]
    pub applet_address: AppletId,
    #[serde(rename = "contract_method")]
    pub applet_method: Arc<String>,
    #[serde(rename = "contract_input_bytes")]
    pub applet_input_bytes: Option<Arc<String>>,
    pub should_hide_args: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Transaction {
    pub is_xpod: bool,
    pub txn_header: TransactionHeader,
    pub verifier: Verifier,
    pub user_txn: UserTransaction,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SubmitTxnRequest {
    pub transaction: Transaction,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nodes read these keys, and the signature covers them.
    #[test]
    fn user_transaction_keeps_its_wire_names() {
        let id = "aaaaaayvitmkip5jdz524cnavebftb5prmgjv32eq5ppvpaxdwgu2knxmu";
        let txn = UserTransaction {
            ty: "SmartContractExecutor".to_string(),
            applet_address: id.parse().unwrap(),
            applet_method: Arc::new("get".to_string()),
            applet_input_bytes: Some(Arc::new("{}".to_string())),
            should_hide_args: true,
        };

        assert_eq!(
            serde_json::to_value(&txn).unwrap(),
            serde_json::json!({
                "type": "SmartContractExecutor",
                "contract_address": id,
                "contract_method": "get",
                "contract_input_bytes": "{}",
                "should_hide_args": true,
            })
        );
    }
}
