use crate::traits::WeilType;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
// Variant names are the platform wire names, kept as-is for compatibility.
#[allow(non_camel_case_types)]
pub enum Model {
    GPT_5POINT1,
    CLAUDE_SONNET,
    MISTRAL_LARGE,
}

impl WeilType for Model {}
