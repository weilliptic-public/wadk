use crate::wallet::errors::InvalidContractIdError;
use base32::{decode, Alphabet};
use serde::{de::Visitor, Deserialize, Serialize};
use std::{str::FromStr, sync::Arc};

/// Length in bytes of a decoded contract id.
const CONTRACT_ID_LEN: usize = 36;

/// Represents the contract id (sometimes also called "contract address") of the Weil Applet (smart contract).
#[derive(Debug, Clone)]
pub struct ContractId(Arc<String>);

impl ContractId {
    /// Constructs a new contract id from a string.
    pub fn new(contract_id: String) -> Result<Self, InvalidContractIdError> {
        ContractId::validate_contract_id_str(&contract_id)?;

        Ok(ContractId(Arc::new(contract_id)))
    }

    pub(crate) fn pod_counter(&self) -> Result<i32, anyhow::Error> {
        let decoded_bytes = decode(Alphabet::Rfc4648Lower { padding: false }, self.0.as_ref())
            .ok_or_else(|| anyhow::Error::msg("base32 decoding failed"))?;

        if decoded_bytes.len() != CONTRACT_ID_LEN {
            return Err(anyhow::Error::msg(format!(
                "invalid contract-id: expected 36 bytes long, got {} bytes",
                decoded_bytes.len()
            )));
        }

        // Extract the first 4 bytes as the u32 pod_id (WeilPodIdCounter)
        let pod_id_bytes: [u8; 4] = decoded_bytes[..4].try_into()?;
        let pod_id_counter = i32::from_be_bytes(pod_id_bytes);

        Ok(pod_id_counter)
    }

    /// A contract id is the unpadded, lowercase RFC 4648 base32 encoding of
    /// 36 bytes (a 4-byte pod counter followed by a 32-byte hash).
    fn validate_contract_id_str(s: &str) -> Result<(), InvalidContractIdError> {
        let decoded = decode(Alphabet::Rfc4648Lower { padding: false }, s).ok_or_else(|| {
            InvalidContractIdError::new(format!("`{}` is not lowercase base32", s))
        })?;

        if decoded.len() != CONTRACT_ID_LEN {
            return Err(InvalidContractIdError::new(format!(
                "`{}` decodes to {} bytes, expected {}",
                s,
                decoded.len(),
                CONTRACT_ID_LEN
            )));
        }

        Ok(())
    }
}

impl Serialize for ContractId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.0.as_ref())
    }
}

struct ContractIdVisitor;

impl<'de> Visitor<'de> for ContractIdVisitor {
    type Value = ContractId;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("struct ContractId")
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        v.parse().map_err(E::custom)
    }
}

impl<'de> Deserialize<'de> for ContractId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_str(ContractIdVisitor)
    }
}

impl std::fmt::Display for ContractId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ContractId {
    type Err = InvalidContractIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ContractId::validate_contract_id_str(s)?;

        Ok(ContractId(Arc::new(s.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base32::encode;

    fn contract_id_for_pod(pod: i32) -> String {
        let mut bytes = pod.to_be_bytes().to_vec();
        bytes.extend([0xab; 32]);
        encode(Alphabet::Rfc4648Lower { padding: false }, &bytes)
    }

    #[test]
    fn accepts_well_formed_ids_and_reads_the_pod_counter() {
        let raw = contract_id_for_pod(7);
        let id = ContractId::new(raw.clone()).unwrap();
        assert_eq!(id.to_string(), raw);
        assert_eq!(id.pod_counter().unwrap(), 7);
        assert_eq!(raw.parse::<ContractId>().unwrap().to_string(), raw);
    }

    #[test]
    fn rejects_malformed_ids() {
        for bad in ["", "not base32!", "ABCDEF", "aaaa"] {
            assert!(
                ContractId::new(bad.to_string()).is_err(),
                "{bad:?} accepted"
            );
        }
    }

    #[test]
    fn deserialization_rejects_malformed_ids() {
        assert!(serde_json::from_str::<ContractId>("\"not-an-id\"").is_err());
    }

    #[test]
    fn serde_round_trips_as_a_plain_string() {
        let raw = contract_id_for_pod(1);
        let id = ContractId::new(raw.clone()).unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{raw}\""));
        assert_eq!(
            serde_json::from_str::<ContractId>(&json)
                .unwrap()
                .to_string(),
            raw
        );
    }
}
