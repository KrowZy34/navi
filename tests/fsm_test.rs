use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::error::FsmError;
use teto_assistant::fsm::state::{Event, State};

#[tokio::test]
async fn test_fsm_full_voice_query_cycle() {
    let (mut fsm, mut rx) = DaemonFsm::new(16);
    assert_eq!(fsm.state(), State::Idle);

    assert_eq!(
        fsm.dispatch(Event::WakeWordDetected).unwrap(),
        State::Listening
    );
    assert_eq!(rx.recv().await.unwrap(), State::Listening);

    assert_eq!(fsm.dispatch(Event::SpeechEnd).unwrap(), State::Thinking);
    assert_eq!(rx.recv().await.unwrap(), State::Thinking);

    assert_eq!(fsm.dispatch(Event::ResponseReady).unwrap(), State::Speaking);
    assert_eq!(rx.recv().await.unwrap(), State::Speaking);

    assert_eq!(fsm.dispatch(Event::PlaybackComplete).unwrap(), State::Idle);
    assert_eq!(rx.recv().await.unwrap(), State::Idle);
}

#[tokio::test]
async fn test_fsm_barge_in_interruption() {
    let (mut fsm, mut rx) = DaemonFsm::new(16);

    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);

    // Discard preceding broadcasts
    while rx.try_recv().is_ok() {}

    // Barge-in: wake word arrives during speaking
    let next = fsm.dispatch(Event::WakeWordDetected).unwrap();
    assert_eq!(next, State::Listening);
    assert_eq!(rx.recv().await.unwrap(), State::Listening);
}

#[tokio::test]
async fn test_fsm_privileged_confirmation_flow() {
    let (mut fsm, _) = DaemonFsm::new(16);

    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    // Privileged command barrier
    let confirm_ev = Event::ConfirmationRequired {
        command: "sudo pacman -Syu".to_string(),
        target: "Kitty (WS 1)".to_string(),
    };
    assert_eq!(fsm.dispatch(confirm_ev).unwrap(), State::Confirming);

    // Confirmed -> back to Thinking to execute
    assert_eq!(fsm.dispatch(Event::Confirmed).unwrap(), State::Thinking);

    // Response ready -> speaking
    assert_eq!(fsm.dispatch(Event::ResponseReady).unwrap(), State::Speaking);
}

#[tokio::test]
async fn test_fsm_privileged_confirmation_timeout() {
    let (mut fsm, _) = DaemonFsm::new(16);

    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ConfirmationRequired {
        command: "rm -rf /tmp/test".to_string(),
        target: "Bash".to_string(),
    })
    .unwrap();
    assert_eq!(fsm.state(), State::Confirming);

    // Timeout -> Idle
    assert_eq!(fsm.dispatch(Event::Timeout).unwrap(), State::Idle);
}

#[tokio::test]
async fn test_fsm_privileged_confirmation_rejected() {
    let (mut fsm, _) = DaemonFsm::new(16);

    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ConfirmationRequired {
        command: "reboot".to_string(),
        target: "System".to_string(),
    })
    .unwrap();

    // Rejected -> Idle
    assert_eq!(fsm.dispatch(Event::Rejected).unwrap(), State::Idle);
}

#[tokio::test]
async fn test_fsm_concurrent_observers() {
    let (mut fsm, mut rx1) = DaemonFsm::new(16);
    let mut rx2 = fsm.subscribe();

    fsm.dispatch(Event::WakeWordDetected).unwrap();

    assert_eq!(rx1.recv().await.unwrap(), State::Listening);
    assert_eq!(rx2.recv().await.unwrap(), State::Listening);
}

#[tokio::test]
async fn test_fsm_invalid_transition_rejection() {
    let (mut fsm, _) = DaemonFsm::new(16);
    assert_eq!(fsm.state(), State::Idle);

    let res = fsm.dispatch(Event::SpeechEnd);
    assert_eq!(
        res,
        Err(FsmError::InvalidTransition(State::Idle, Event::SpeechEnd))
    );
    assert_eq!(fsm.state(), State::Idle);
}
