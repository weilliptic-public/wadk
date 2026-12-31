use serde::{Deserialize, Serialize};
use wadk::errors::WeilError;
use wadk::wallet::{applet::AppletId, streaming::ByteStream, wallet::Wallet, WeilClient, WeilAppletClient};

struct BaseAgentClient {
    client: WeilAppletClient,
}

impl BaseAgentClient {
    pub fn new(applet_id: AppletId, wallet: Wallet) -> Result<Self, anyhow::Error> {
        Ok(BaseAgentClient {
            client: WeilClient::new(wallet, None)?.to_applet_client(applet_id),
        })
    }

    pub async fn run_task(&self, task_prompt: String) -> Result<String, anyhow::Error> {
        #[derive(Serialize)]
        struct Args {
            task_prompt: String,
        }

        let args = Args { task_prompt };

        let resp = self.client.execute("run_task".to_string(), serde_json::to_string(&args).unwrap(), None, None).await?;

        let txn_result = serde_json::from_str::<Result<String, WeilError>>(&resp.txn_result)?;
        let result = txn_result?;
        let result = serde_json::from_str::<String>(&result)?;

        Ok(result)
    }

}

#[tokio::main]
async fn main() {
    let wallet = Wallet::from_wallet_file("wallet.wc").unwrap();

    // put your applet id here!
    let applet_id = "00000002ef5e2433d9ffd69f0413622bae0fb3a3db12720a837e88874717d24a478d16ee"
        .parse::<AppletId>()
        .unwrap();

    let client = BaseAgentClient::new(applet_id, wallet).unwrap();
    let task_prompt = "<YOUR_PROMPT_HERE>";
    let data = client.run_task(task_prompt.to_string()).await;
}
