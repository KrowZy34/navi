use teto_assistant::detector::accumulator::SpeechAccumulator;
use teto_assistant::detector::traits::{VadDetector, VadStatus, WakeWordDetector, WakeWordStatus};
use teto_assistant::detector::vad::MockVadDetector;
use teto_assistant::detector::wakeword::MockWakeWordDetector;
use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::state::{Event, State};

#[test]
fn test_wake_word_triggers_listening_transition() {
    let (mut fsm, _) = DaemonFsm::new(16);
    assert_eq!(fsm.state(), State::Idle);

    let mut ww_detector = MockWakeWordDetector::new(0.60);
    ww_detector.set_next_confidence(0.85);

    let dummy_audio = vec![0.1f32; 1280];
    let status = ww_detector.process_frame(&dummy_audio).unwrap();

    match status {
        WakeWordStatus::Detected { confidence } => {
            assert!(confidence >= 0.60);
            let next_state = fsm.dispatch(Event::WakeWordDetected).unwrap();
            assert_eq!(next_state, State::Listening);
        }
        WakeWordStatus::NotDetected => panic!("Expected wake word detection"),
    }
}

#[test]
fn test_vad_speech_accumulation_and_silence_cutoff() {
    let (mut fsm, _) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    assert_eq!(fsm.state(), State::Listening);

    let mut vad_detector = MockVadDetector::new(0.50, 700);
    let mut accumulator = SpeechAccumulator::new(480_000);

    // 1. Ingest active speech: 3 chunks of 512 samples with high probability
    vad_detector.queue_probabilities(vec![0.85, 0.90, 0.80]);
    let chunk = [0.25f32; 512];

    for _ in 0..3 {
        let status = vad_detector.process_chunk(&chunk).unwrap();
        assert!(matches!(status, VadStatus::Speech { .. }));
        accumulator.push_samples(&chunk);
    }
    assert_eq!(accumulator.len(), 1536);

    // 2. Ingest silence chunks until 700ms cutoff (22 chunks of 32ms = 704ms)
    let silence_chunk = [0.01f32; 512];
    let mut speech_ended = false;

    for _ in 0..22 {
        vad_detector.set_next_probability(0.10);
        let status = vad_detector.process_chunk(&silence_chunk).unwrap();
        accumulator.push_samples(&silence_chunk);
        if let VadStatus::Silence {
            speech_ended: true, ..
        } = status
        {
            speech_ended = true;
            break;
        }
    }

    assert!(
        speech_ended,
        "VAD should signal speech completion after 700ms silence"
    );

    // 3. Dispatch SpeechEnd to FSM and flush accumulated speech buffer
    let next_state = fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(next_state, State::Thinking);

    let audio_payload = accumulator.flush();
    assert!(!audio_payload.is_empty());
    assert!(accumulator.is_empty());
}

#[test]
fn test_barge_in_speaking_to_listening() {
    let (mut fsm, _) = DaemonFsm::new(16);

    // Drive FSM to Speaking state
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);

    // In Speaking state, WakeWordDetector remains active for barge-in
    let mut ww_detector = MockWakeWordDetector::new(0.60);
    ww_detector.set_next_confidence(0.78);

    let audio_frame = vec![0.05f32; 1280];
    let status = ww_detector.process_frame(&audio_frame).unwrap();

    if let WakeWordStatus::Detected { .. } = status {
        let next_state = fsm.dispatch(Event::WakeWordDetected).unwrap();
        assert_eq!(next_state, State::Listening);
    } else {
        panic!("Expected barge-in wake word detection");
    }
}
