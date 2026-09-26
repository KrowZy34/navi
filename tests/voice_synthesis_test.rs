use std::sync::Arc;
use std::time::Instant;
use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::state::{Event, State};
use teto_assistant::playback::{AudioSink, MockAudioSink, PlaybackStatus};
use teto_assistant::synthesis::{
    MockTtsEngine, MockVoiceConverter, SynthesisError, VoiceSynthesisEngine,
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn test_e2e_text_to_speaking_to_idle() {
    let (mut fsm, _) = DaemonFsm::new(16);
    // Transition FSM to Thinking (Idle -> Listening -> Thinking)
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    assert_eq!(fsm.state(), State::Listening);
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    // Initialize voice synthesis engine with mock TTS & RVC
    let tts = Arc::new(MockTtsEngine::new());
    let rvc = Arc::new(MockVoiceConverter::new());
    let engine = VoiceSynthesisEngine::new(tts, rvc);

    let sink = Arc::new(MockAudioSink::new());

    // 1. Synthesize speech for cognitive response
    let response_text = "¡Hola Edward! He compilado el proyecto exitosamente.";
    let audio = engine.synthesize_speech(response_text).await.unwrap();
    assert!(!audio.is_empty());
    assert_eq!(audio.sample_rate, 22050);

    // 2. Transition FSM: Thinking -> Speaking
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);

    // 3. Play audio through sink
    let cancel = CancellationToken::new();
    let status = sink.play(audio, cancel).await.unwrap();
    assert_eq!(status, PlaybackStatus::Completed);
    assert_eq!(sink.completed_count(), 1);

    // 4. Playback completes -> transition to Idle
    fsm.dispatch(Event::PlaybackComplete).unwrap();
    assert_eq!(fsm.state(), State::Idle);
}

#[tokio::test]
async fn test_e2e_barge_in_speaking_to_listening() {
    let (mut fsm, _) = DaemonFsm::new(16);
    // Put FSM into Speaking state
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);

    let tts = Arc::new(MockTtsEngine::new());
    let rvc = Arc::new(MockVoiceConverter::new());
    let engine = VoiceSynthesisEngine::new(tts, rvc);

    let audio = engine
        .synthesize_speech("Reproduciendo respuesta larga de prueba...")
        .await
        .unwrap();
    let sink = Arc::new(MockAudioSink::new());
    let cancel = CancellationToken::new();

    // Spawn playback task
    let sink_clone = Arc::clone(&sink);
    let cancel_clone = cancel.clone();
    let playback_handle = tokio::spawn(async move { sink_clone.play(audio, cancel_clone).await });

    // Simulate barge-in wake word detected while speaking
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let start_cancel = Instant::now();
    cancel.cancel(); // Abort playback stream

    // FSM transitions directly from Speaking -> Listening on WakeWordDetected
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    assert_eq!(fsm.state(), State::Listening);

    let playback_result = playback_handle.await.unwrap().unwrap();
    let elapsed = start_cancel.elapsed();

    assert_eq!(playback_result, PlaybackStatus::Cancelled);
    assert_eq!(sink.cancelled_count(), 1);
    assert!(
        elapsed < std::time::Duration::from_millis(20),
        "Barge-in cancellation exceeded 20ms: {:?}",
        elapsed
    );
}

#[tokio::test]
async fn test_e2e_rvc_failure_fallback_to_base_tts() {
    let tts = Arc::new(MockTtsEngine::new());
    // Simulate RVC server / GPU failure
    let rvc = Arc::new(MockVoiceConverter::with_canned(vec![Err(
        SynthesisError::ConversionFailed("CUDA out of memory".to_string()),
    )]));

    // Fallback is enabled by default
    let engine = VoiceSynthesisEngine::new(tts, rvc);

    let audio_res = engine.synthesize_speech("Respuesta con fallback").await;
    assert!(
        audio_res.is_ok(),
        "Expected fallback to base audio but got error"
    );
    let audio = audio_res.unwrap();
    assert!(!audio.is_empty());
    assert_eq!(audio.sample_rate, 22050);
}

#[tokio::test]
async fn test_e2e_empty_text_rejection() {
    let tts = Arc::new(MockTtsEngine::new());
    let rvc = Arc::new(MockVoiceConverter::new());
    let engine = VoiceSynthesisEngine::new(tts, rvc);

    let err1 = engine.synthesize_speech("").await.unwrap_err();
    assert_eq!(err1, SynthesisError::EmptyText);

    let err2 = engine.synthesize_speech("   \t\n  ").await.unwrap_err();
    assert_eq!(err2, SynthesisError::EmptyText);
}

#[tokio::test]
async fn test_e2e_tts_failure_propagation() {
    let tts = Arc::new(MockTtsEngine::with_canned(vec![Err(
        SynthesisError::GenerationFailed("Piper subprocess killed".to_string()),
    )]));
    let rvc = Arc::new(MockVoiceConverter::new());
    let engine = VoiceSynthesisEngine::new(tts, rvc);

    let err = engine
        .synthesize_speech("Texto no sintetizable")
        .await
        .unwrap_err();
    assert_eq!(
        err,
        SynthesisError::GenerationFailed("Piper subprocess killed".to_string())
    );
}
