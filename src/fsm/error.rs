use crate::fsm::state::{Event, State};
use thiserror::Error;

/// Finite state machine error variants.
#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum FsmError {
    #[error("Invalid transition: {0:?} on {1:?}")]
    InvalidTransition(State, Event),
}
