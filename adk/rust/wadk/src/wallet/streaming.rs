use crate::wallet::errors::StreamError;
use bytes::Bytes;
use futures_util::Stream;
use std::{
    pin::Pin,
    task::{Context, Poll},
};

/// Represents the streaming response from the `WeilChain` platform.
/// This is the return type of the `execute_with_streaming` methods of the clients i.e `WeilClient` and `WeilContractClient`.
///
/// <br>
///
/// # Example
/// Below is a complete example of the client code for calling a `ask_llm` exported method of a contract which returns a `ByteStream` response.
/// It shows how the response is processed using `next` on the `ByteStream` and interpreting raw bytes i.e `Vec<u8>` as `UTF-8 encoded` string.
///
/// Each item is a `Result`: a transport error part-way through the response is
/// yielded as `Err` (and ends the stream) rather than looking like a normal end.
/// ```no_run
/// use futures_util::StreamExt;
/// use serde::Serialize;
/// use std::io;
/// use std::io::Write;
/// use wadk::wallet::{
///     contract::ContractId,
///     streaming::ByteStream,
///     wallet::Wallet,
///     WeilClient, WeilContractClient,
/// };
///
/// struct StreamingClient {
///     client: WeilContractClient,
/// }
///
/// impl StreamingClient {
///     pub fn new(contract_id: ContractId, wallet: Wallet) -> Result<Self, anyhow::Error> {
///         Ok(StreamingClient {
///             client: WeilClient::new(wallet, None)?.to_contract_client(contract_id),
///         })
///     }
///
///     pub async fn ask_llm(&self, prompt: String) -> Result<ByteStream, anyhow::Error> {
///         #[derive(Serialize)]
///         struct Args {
///             prompt: String,
///         }
///
///         let args = Args { prompt };
///
///         let resp = self
///             .client
///             .execute_with_streaming(
///                 "ask_llm".to_string(),
///                 serde_json::to_string(&args)?,
///                 None,
///             )
///             .await?;
///
///         Ok(resp)
///     }
/// }
///
/// async fn run() -> anyhow::Result<()> {
///     let wallet = Wallet::from_wallet_file("wallet.wc")?;
///
///     // put your contract id here!
///     let contract_id = "aaaaaayvitmkip5jdz524cnavebftb5prmgjv32eq5ppvpaxdwgu2knxmu"
///         .parse::<ContractId>()?;
///
///     let client = StreamingClient::new(contract_id, wallet)?;
///
///     let mut res = client
///         .ask_llm("Why is sky blue ?".to_string())
///         .await?;
///
///     let mut stdout = io::stdout();
///
///     while let Some(chunk) = res.next().await {
///         print!("{}", String::from_utf8(chunk?)?);
///         stdout.flush()?;
///     }
///
///     println!("\n");
///     Ok(())
/// }
/// ```
pub struct ByteStream {
    stream: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    failed: bool,
}

impl std::fmt::Debug for ByteStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByteStream")
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl ByteStream {
    pub(crate) fn new<T: Stream<Item = reqwest::Result<Bytes>> + Send + 'static>(
        stream: T,
    ) -> Self {
        ByteStream {
            stream: Box::pin(stream),
            failed: false,
        }
    }
}

impl Stream for ByteStream {
    type Item = Result<Vec<u8>, StreamError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // After an error the underlying body is in an unknown state, so the
        // stream is fused: the error is reported once and then it ends.
        if self.failed {
            return Poll::Ready(None);
        }

        match self.stream.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Ready(Some(Ok(bytes))) => Poll::Ready(Some(Ok(bytes.to_vec()))),
            Poll::Ready(Some(Err(err))) => {
                self.failed = true;
                Poll::Ready(Some(Err(StreamError(err))))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};

    fn transport_error() -> reqwest::Error {
        reqwest::Client::new()
            .get("not a url")
            .build()
            .expect_err("an invalid URL fails to build")
    }

    #[tokio::test]
    async fn yields_chunks_then_reports_an_error_once_and_ends() {
        let mut stream = ByteStream::new(stream::iter(vec![
            Ok(Bytes::from_static(b"hello ")),
            Err(transport_error()),
            Ok(Bytes::from_static(b"never seen")),
        ]));

        assert_eq!(stream.next().await.unwrap().unwrap(), b"hello ");
        assert!(stream.next().await.unwrap().is_err());
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn a_clean_end_is_none() {
        let mut stream = ByteStream::new(stream::iter(vec![Ok(Bytes::from_static(b"x"))]));
        assert_eq!(stream.next().await.unwrap().unwrap(), b"x");
        assert!(stream.next().await.is_none());
    }
}
