mod counter;

use serde::{Deserialize, Serialize};
use wadk::macros::{constructor, mutate, query, applet, WeilType};
use crate::counter::Counter;


pub trait CrossCounter {
    fn new() -> Result<Self, String>
    where
        Self: Sized;
    fn fetch_counter_from(&self, applet_id: String) -> Result<usize,String>;
    fn increment_counter_of(&mut self, applet_id: String) -> Result<(),String>;
}

#[derive(Serialize, Deserialize, WeilType)]
pub struct CrossCounterAppletState {
    // define your applet state here!
}

#[applet]
impl CrossCounter for CrossCounterAppletState {
    #[constructor]
    fn new() -> Result<Self, String>
    where
        Self: Sized,
    {
        Ok(CrossCounterAppletState {})
    }

    #[query]
    fn fetch_counter_from(&self, applet_id: String) -> Result<usize,String> {
        let counter = Counter::new(applet_id);
        counter.get_count().map_err(|err| err.to_string())
    }

    #[mutate]
    fn increment_counter_of(&mut self, applet_id: String) -> Result<(),String> {
        let counter = Counter::new(applet_id);
        counter.increment().map_err(|err| err.to_string())
    }

}
