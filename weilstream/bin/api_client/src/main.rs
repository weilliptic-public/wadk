use std::str::FromStr;
use weil_wallet::contract::ContractId;
use weilstream_sdk::{consumer::WeilStreamConsumer, producer::WeilStreamProducer};

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    // Agent identity and its secret key, as issued by the Agent Registry.
    let identity = "<agent_identity>";
    let secret_key = "<agent_secret_key>";

    let consumer_applet_id =
        ContractId::from_str("<consumer_applet_id>")?;
    let mut consumer = WeilStreamConsumer::from_identity(
        consumer_applet_id,
        10,
        identity.to_string(),
        secret_key.to_string(),
        None,
    )
    .await?;

    let producer_applet_id =
        ContractId::from_str("<producer_applet_id>")?;
    let producer = WeilStreamProducer::from_identity(
        producer_applet_id,
        identity.to_string(),
        secret_key.to_string(),
        None,
    )
    .await?;

    consumer.subscribe(&["<topic>".to_string()]);
    let r = consumer.poll(None).await?;
    println!("Records: {:?}", r);

    println!("-----------------------------------------------");

    for i in 0..100 {
        producer
            .publish_async("<topic>", format!("New record {}", i))
            .await?;

        let r = consumer.poll(None).await?;
        println!("Records: {:?}", r);

        println!("-----------------------------------------------");
    }

    Ok(())
}
