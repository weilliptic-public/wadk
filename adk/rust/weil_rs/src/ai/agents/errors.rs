use serde::Serialize;
use std::fmt;
use thiserror::Error;

/// Error from executing an agent task.
#[derive(Debug, Serialize, Error)]
pub struct TaskExecutorError {
    /// Serialized error message; also used as the `Display` output.
    pub serialized_err: String,
}

impl fmt::Display for TaskExecutorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.serialized_err)
    }
}
