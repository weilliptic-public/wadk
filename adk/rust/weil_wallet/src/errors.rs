use thiserror::Error;

#[derive(Debug, Error)]
#[error("invalid contract id: {}", self.msg)]
pub struct InvalidContractIdError {
    msg: String,
}

impl InvalidContractIdError {
    pub(crate) fn new(msg: String) -> Self {
        Self { msg }
    }
}
