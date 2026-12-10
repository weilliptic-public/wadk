use crate::traits::WeilType;
use serde::{Deserialize, Serialize};

/// AI model an agent task runs on.
#[derive(Debug, Serialize, Deserialize, Clone)]
// Variant names are the platform wire names, kept as-is for compatibility.
#[allow(non_camel_case_types)]
#[non_exhaustive]
pub enum Model {
    /// OpenAI GPT-5.1.
    GPT_5POINT1,
    /// Anthropic Claude Sonnet.
    CLAUDE_SONNET,
    /// Mistral Large.
    MISTRAL_LARGE,
}

impl WeilType for Model {}
