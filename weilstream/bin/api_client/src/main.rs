use std::str::FromStr;
use weil_wallet::contract::ContractId;
use weil_wallet::k256::ecdsa::{Signature, SigningKey, signature::Signer};
use weilstream_sdk::{consumer::WeilStreamConsumer, producer::WeilStreamProducer};

// Signs with the agent auth key, as issued by the Agent Registry.
// k256 hashes the message with SHA-256 and returns a compact secp256k1 signature.
async fn sign(message: Vec<u8>) -> anyhow::Result<String> {
    let key = hex::decode("<agent_secret_key>")?;
    let signature: Signature = SigningKey::from_slice(&key)?.try_sign(&message)?;
    Ok(hex::encode(signature.to_bytes()))
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    // Agent identity, as issued by the Agent Registry.
    let identity = "<agent_identity>";

    let consumer_applet_id = ContractId::from_str("<consumer_applet_id>")?;
    let mut consumer =
        WeilStreamConsumer::from_identity(consumer_applet_id, 10, identity.to_string(), sign, None)
            .await?;

    let producer_applet_id = ContractId::from_str("<producer_applet_id>")?;
    let producer =
        WeilStreamProducer::from_identity(producer_applet_id, identity.to_string(), sign, None)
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
