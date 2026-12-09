use serde::{Deserialize, Serialize};
use weil_macros::{WeilType, constructor, mutate, query, smart_contract};
use weil_rs::runtime::Runtime;
use weil_rs::ai::agents::{base::BaseAgentHelper, Model};


const BASE_AGENT_HELPER_NAME: &str = "base_agent_helper::weil";

/// Returned (serialized) when a task fails, so the caller can fix the cause
/// and resume from `resume_task_index` via `update_resume_task_index`.
#[derive(Serialize)]
struct TaskError<'a> {
    resume_task_index: u32,
    previous_task_result: Option<String>,
    remaining_task_descriptions: &'a [String],
    error: String,
}

trait MultiAgent {
    fn new(description: String, agent_addresses: Vec<String>) -> Result<Self, String>
    where
        Self: Sized;
    async fn run_tasks(&self, task_descriptions: Vec<String>) -> Result<String, String>;
    async fn update_resume_task_index(&mut self, index: u32, previous_task_result: Option<String>);
}

#[derive(Serialize, Deserialize, WeilType)]
pub struct MultiAgentContractState {
    // define your contract state here!
    description: String,
    agent_addresses: Vec<String>,
    resume_task_index: u32,
    optional_task_previous_result: Option<String>,
}

#[smart_contract]
impl MultiAgent for MultiAgentContractState {
    /// Creates a new MultiAgent contract instance
    /// 
    /// # Arguments
    /// * `description` - Description of the multi-agent system's purpose
    /// * `agent_addresses` - List of contract addresses for individual agents
    #[constructor]
    fn new(description: String, agent_addresses: Vec<String>) -> Result<Self, String>
    where
        Self: Sized,
    {
        let multi_agent = MultiAgentContractState {
            description,
            agent_addresses,
            resume_task_index: 0,
            optional_task_previous_result: None,
        };

        Ok(multi_agent)
    }

    /// Executes multiple tasks across different agents
    /// 
    /// # Arguments
    /// * `task_descriptions` - List of task descriptions to be executed
    /// 
    /// # Returns
    /// The aggregated result of all task executions
    #[query]
    async fn run_tasks(&self, task_descriptions: Vec<String>) -> Result<String, String> {
        // safe to unwrap here.
        let base_agent_helper_address =
            Runtime::contract_id_for_name(BASE_AGENT_HELPER_NAME).unwrap();
        let base_agent_helper = BaseAgentHelper::new(base_agent_helper_address);
        let resume_task_index = self.resume_task_index as usize;

        let Some(tasks) = task_descriptions.get(resume_task_index..) else {
            return Err(format!(
                "resume task index {} is past the {} task descriptions",
                resume_task_index,
                task_descriptions.len()
            ));
        };

        // Tasks run in order; each one sees the previous task's result.
        let mut previous_task_result = self.optional_task_previous_result.clone();

        for (offset, task) in tasks.iter().enumerate() {
            let task_prompt = match &previous_task_result {
                Some(previous) => format!("{}\n\nResult of the previous task:\n{}", task, previous),
                None => task.clone(),
            };

            let result = base_agent_helper.run_task(
                self.agent_addresses.clone(),
                vec![],
                Model::GPT_5POINT1,
                Some("<api_key>".to_string()),
                task_prompt,
            );

            match result {
                Ok(result) => previous_task_result = Some(result),
                Err(err) => {
                    return Err(serde_json::to_string(&TaskError {
                        resume_task_index: (resume_task_index + offset) as u32,
                        previous_task_result,
                        remaining_task_descriptions: &tasks[offset..],
                        error: err.to_string(),
                    })
                    .map_err(|err| err.to_string())?);
                }
            }
        }

        Ok(previous_task_result.unwrap_or_default())
    }

    /// Updates the resume task index to allow continuing from a specific task
    /// 
    /// # Arguments
    /// * `index` - The task index from which to resume execution
    /// * `previous_task_result` - Optional result from the previous task execution
    #[mutate]
    async fn update_resume_task_index(&mut self, index: u32, previous_task_result: Option<String>) {
        self.resume_task_index = index;
        self.optional_task_previous_result = previous_task_result;
    }
}
