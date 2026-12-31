
use serde::{Deserialize, Serialize};
use anyhow::Result;
use wadk::runtime::Runtime;


pub struct Counter {
    applet_id: String,
}

impl Counter {
    pub fn new(applet_id: String) -> Self {
        Counter {
            applet_id,
        }
    }
}

impl Counter {
    pub fn get_count(&self) -> Result<usize> {
        let serialized_args = None;

        let resp = Runtime::call_applet::<usize>(
            self.applet_id.clone(),
            "get_count".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    pub fn increment(&self) -> Result<()> {
        let serialized_args = None;

        let resp = Runtime::call_applet::<()>(
            self.applet_id.clone(),
            "increment".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }

    pub fn set_value(&self, val: usize) -> Result<()> {

        #[derive(Debug, Serialize)]
        struct set_valueArgs {
            val: usize,
        }

        let serialized_args = Some(serde_json::to_string(&set_valueArgs { val })?);

        let resp = Runtime::call_applet::<()>(
            self.applet_id.clone(),
            "set_value".to_string(),
            serialized_args,
        )?;

        Ok(resp)
    }
}
