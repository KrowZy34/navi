use crate::fsm::error::FsmError;
use crate::fsm::state::{Event, State};
use tokio::sync::broadcast;

/// Finite state machine coordinator broadcasting state updates to decoupled observers.
pub struct DaemonFsm {
    pub state: State,
    pub tx: broadcast::Sender<State>,
}

impl DaemonFsm {
    /// Creates a new state machine initialized to `State::Idle` with the given channel capacity.
    pub fn new(capacity: usize) -> (Self, broadcast::Receiver<State>) {
        let (tx, rx) = broadcast::channel(capacity);
        (
            Self {
                state: State::Idle,
                tx,
            },
            rx,
        )
    }

    /// Dispatches an event, performing a state transition and broadcasting the new state.
    pub fn dispatch(&mut self, ev: Event) -> Result<State, FsmError> {
        let next_state = self.state.next(&ev)?;
        self.state = next_state;
        let _ = self.tx.send(next_state);
        Ok(next_state)
    }

    /// Returns the current state.
    pub fn state(&self) -> State {
        self.state
    }

    /// Subscribes a new receiver to state change notifications.
    pub fn subscribe(&self) -> broadcast::Receiver<State> {
        self.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_daemon_fsm_standard_cycle() {
        let (mut fsm, mut rx) = DaemonFsm::new(16);
        assert_eq!(fsm.state(), State::Idle);

        let s1 = fsm.dispatch(Event::WakeWordDetected).unwrap();
        assert_eq!(s1, State::Listening);
        assert_eq!(rx.recv().await.unwrap(), State::Listening);

        let s2 = fsm.dispatch(Event::SpeechEnd).unwrap();
        assert_eq!(s2, State::Thinking);
        assert_eq!(rx.recv().await.unwrap(), State::Thinking);

        let s3 = fsm.dispatch(Event::ResponseReady).unwrap();
        assert_eq!(s3, State::Speaking);
        assert_eq!(rx.recv().await.unwrap(), State::Speaking);

        let s4 = fsm.dispatch(Event::PlaybackComplete).unwrap();
        assert_eq!(s4, State::Idle);
        assert_eq!(rx.recv().await.unwrap(), State::Idle);
    }

    #[tokio::test]
    async fn test_daemon_fsm_invalid_transition_rejection() {
        let (mut fsm, _) = DaemonFsm::new(16);
        let err = fsm.dispatch(Event::SpeechEnd).unwrap_err();
        assert_eq!(
            err,
            FsmError::InvalidTransition(State::Idle, Event::SpeechEnd)
        );
        assert_eq!(fsm.state(), State::Idle);
    }

    #[tokio::test]
    async fn test_daemon_fsm_barge_in() {
        let (mut fsm, mut rx) = DaemonFsm::new(16);
        fsm.dispatch(Event::WakeWordDetected).unwrap();
        fsm.dispatch(Event::SpeechEnd).unwrap();
        fsm.dispatch(Event::ResponseReady).unwrap();
        assert_eq!(fsm.state(), State::Speaking);

        // Discard previous states from rx
        while rx.try_recv().is_ok() {}

        // Barge-in: Wake word while speaking
        let s = fsm.dispatch(Event::WakeWordDetected).unwrap();
        assert_eq!(s, State::Listening);
        assert_eq!(rx.recv().await.unwrap(), State::Listening);
    }
}
