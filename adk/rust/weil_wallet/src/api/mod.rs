use crate::{streaming::ByteStream, transaction::TransactionResult, utils::compress};
use request::SubmitTxnRequest;
use reqwest::{multipart, Client, Response};

/// Transaction request types sent to the platform.
pub mod request;

pub(crate) struct PlatformApi;

impl PlatformApi {
    async fn submit_transaction_inner(
        sentinel_host: String,
        payload: SubmitTxnRequest,
        client: Client,
        is_non_blocking: bool,
    ) -> Result<Response, anyhow::Error> {
        let tx_payload = compress(&payload).map_err(|err| {
            anyhow::Error::msg(format!("payload compression failed: {}", err.to_string()))
        })?;

        let form = multipart::Form::new().part(
            "transaction",
            multipart::Part::bytes(tx_payload)
                .file_name("transaction_data")
                .mime_str("application/octet-stream")?,
        );

        let mut request = client
            .post(format!("{}/contracts/execute_smartcontract", sentinel_host))
            .multipart(form);

        if is_non_blocking {
            request = request.header("x-non-blocking", "true");
        }

        let response = request.send().await?;

        if !response.status().is_success() {
            return Err(anyhow::Error::msg(format!(
                "failed to submit the transaction: {:?}",
                response.text().await?
            )));
        }

        Ok(response)
    }

    pub async fn submit_transaction(
        sentinel_host: String,
        payload: SubmitTxnRequest,
        client: Client,
        is_non_blocking: bool,
    ) -> anyhow::Result<TransactionResult> {
        let response =
            PlatformApi::submit_transaction_inner(sentinel_host, payload, client, is_non_blocking)
                .await?;

        if is_non_blocking {
            return Ok(TransactionResult::default());
        }

        let result = response.json::<TransactionResult>().await?;

        Ok(result)
    }

    /// Submits a mutate without waiting for it to be executed, returning its ticket.
    /// Use [`PlatformApi::txn_status`] with the ticket to follow the transaction.
    pub async fn submit_transaction_non_blocking(
        sentinel_host: String,
        payload: SubmitTxnRequest,
        client: Client,
    ) -> anyhow::Result<String> {
        let response =
            PlatformApi::submit_transaction_inner(sentinel_host, payload, client, true).await?;
        let body: serde_json::Value = response.json().await?;

        body.get("txn_ticket")
            .and_then(|ticket| ticket.as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow::Error::msg(format!("no txn_ticket in response: {}", body)))
    }

    /// Returns the status of a transaction by its ticket.
    pub async fn txn_status(
        sentinel_host: &str,
        client: Client,
        txn_ticket: &str,
    ) -> anyhow::Result<TransactionResult> {
        let response = client
            .post(format!("{}/txn_status", sentinel_host))
            .json(&serde_json::json!({ "txn_ticket": txn_ticket }))
            .send()
            .await?;

        if !response.status().is_success() {
            return Err(anyhow::Error::msg(format!(
                "failed to get the transaction status: {}",
                response.text().await?
            )));
        }

        Ok(response.json::<TransactionResult>().await?)
    }

    pub async fn submit_transaction_with_streaming(
        sentinel_host: String,
        payload: SubmitTxnRequest,
        client: Client,
    ) -> anyhow::Result<ByteStream> {
        let response =
            PlatformApi::submit_transaction_inner(sentinel_host, payload, client, false).await?;
        let stream = response.bytes_stream();

        Ok(ByteStream::new(stream))
    }
}
