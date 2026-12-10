use crate::fsm::error::FsmError;

/// Mutually exclusive daemon states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Idle,
    Listening,
    Thinking,
    Speaking,
    Confirming,
}

/// Lifecycle, cognitive, and audio events driving state machine transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    WakeWordDetected,
    SpeechEnd,
    ResponseReady,
    ConfirmationRequired { command: String, target: String },
    Confirmed,
    Rejected,
    Timeout,
    PlaybackComplete,
    ContinueListening,
}

impl State {
    /// Evaluates the deterministic state transition for an incoming event.
    pub fn next(&self, event: &Event) -> Result<State, FsmError> {
        match (self, event) {
            // Idle state transitions
            (State::Idle, Event::WakeWordDetected) => Ok(State::Listening),

            // Listening state transitions
            (State::Listening, Event::SpeechEnd) => Ok(State::Thinking),
            (State::Listening, Event::Timeout) => Ok(State::Idle),
            (State::Listening, Event::Rejected) => Ok(State::Idle),

            // Thinking state transitions
            (State::Thinking, Event::ResponseReady) => Ok(State::Speaking),
            (State::Thinking, Event::ConfirmationRequired { .. }) => Ok(State::Confirming),
            (State::Thinking, Event::Timeout) => Ok(State::Idle),
            (State::Thinking, Event::Rejected) => Ok(State::Idle),

            // Confirming state transitions
            (State::Confirming, Event::Confirmed) => Ok(State::Thinking),
            (State::Confirming, Event::Rejected) => Ok(State::Idle),
            (State::Confirming, Event::Timeout) => Ok(State::Idle),

            // Speaking state transitions
            (State::Speaking, Event::PlaybackComplete) => Ok(State::Idle),
            (State::Speaking, Event::ContinueListening) => Ok(State::Listening), // Continuous Live mode
            (State::Speaking, Event::WakeWordDetected) => Ok(State::Listening), // Barge-in interruption

            // Any disallowed state transition
            (current, ev) => Err(FsmError::InvalidTransition(*current, ev.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_transitions() {
        assert_eq!(
            State::Idle.next(&Event::WakeWordDetected),
            Ok(State::Listening)
        );
        assert_eq!(
            State::Listening.next(&Event::SpeechEnd),
            Ok(State::Thinking)
        );
        assert_eq!(
            State::Thinking.next(&Event::ResponseReady),
            Ok(State::Speaking)
        );
        assert_eq!(
            State::Thinking.next(&Event::ConfirmationRequired {
                command: "sudo pacman -Syu".to_string(),
                target: "Kitty".to_string(),
            }),
            Ok(State::Confirming)
        );
        assert_eq!(
            State::Confirming.next(&Event::Confirmed),
            Ok(State::Thinking)
        );
        assert_eq!(State::Confirming.next(&Event::Rejected), Ok(State::Idle));
        assert_eq!(State::Confirming.next(&Event::Timeout), Ok(State::Idle));
        assert_eq!(
            State::Speaking.next(&Event::PlaybackComplete),
            Ok(State::Idle)
        );
    }

    #[test]
    fn test_barge_in_interruption_during_speaking() {
        assert_eq!(
            State::Speaking.next(&Event::WakeWordDetected),
            Ok(State::Listening)
        );
    }

    #[test]
    fn test_live_mode_continue_listening_transition() {
        assert_eq!(
            State::Speaking.next(&Event::ContinueListening),
            Ok(State::Listening)
        );
    }

    #[test]
    fn test_invalid_transitions() {
        assert_eq!(
            State::Idle.next(&Event::SpeechEnd),
            Err(FsmError::InvalidTransition(State::Idle, Event::SpeechEnd))
        );
        assert_eq!(
            State::Listening.next(&Event::PlaybackComplete),
            Err(FsmError::InvalidTransition(
                State::Listening,
                Event::PlaybackComplete
            ))
        );
        assert_eq!(
            State::Confirming.next(&Event::ResponseReady),
            Err(FsmError::InvalidTransition(
                State::Confirming,
                Event::ResponseReady
            ))
        );
    }
}
