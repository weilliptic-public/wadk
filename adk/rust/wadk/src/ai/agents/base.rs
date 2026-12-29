//! Base agent helper for running single tasks via applet calls.

use crate::{ai::agents::Model, runtime::Runtime};
use anyhow::Result;
use serde::Serialize;

/// Helper for interacting with a base (single-task) agent applet.
#[derive(Debug)]
pub struct BaseAgentHelper {
    applet_id: String,
}

impl BaseAgentHelper {
    /// Creates a new [`BaseAgentHelper`] bound to the given agent applet.
    ///
    /// # Arguments
    ///
    /// * `applet_id` - The applet ID of the base agent to invoke.
    pub fn new(applet_id: String) -> Self {
        BaseAgentHelper { applet_id }
    }
}

impl BaseAgentHelper {
    /// Runs a single task by calling the agent applet's `run_task` entrypoint.
    ///
    /// # Arguments
    ///
    /// * `task_prompt` - The natural language prompt describing the task.
    ///
    /// # Returns
    ///
    /// The task result as a string on success.
    ///
    /// # Errors
    ///
    /// Returns an error if the applet call fails or the response cannot be parsed.
    pub fn run_task(
        &self,
        mcp_applet_addresses: Vec<String>,
        server_names: Vec<String>,
        model: Model,
        model_key: Option<String>,
        task_prompt: String,
    ) -> Result<String> {
        #[derive(Debug, Serialize)]
        struct RunTaskArgs {
            // The argument name `run_task` is deployed with.
            #[serde(rename = "mcp_contract_addresses")]
            mcp_applet_addresses: Vec<String>,
            server_names: Vec<String>,
            model: Model,
            model_key: Option<String>,
            task_prompt: String,
        }

        let serialized_args = Some(serde_json::to_string(&RunTaskArgs {
            mcp_applet_addresses,
            server_names,
            model,
            model_key,
            task_prompt,
        })?);

        let resp = Runtime::call_applet::<String>(
            self.applet_id.to_string(),
            "run_task".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }
}
