use navi::cognitive::MockLlmClient;
use navi::cognitive::engine::{CognitiveEngine, SentenceChunker};
use navi::fsm::engine::DaemonFsm;
use navi::fsm::state::{Event, State};
use navi::memory::sqlite::SqliteMemoryStore;
use navi::memory::traits::MemoryStore;
use navi::playback::sink::resample_audio;
use navi::stt::traits::{SttEngine, SttResult};
use navi::stt::whisper::WhisperCliSttEngine;
use navi::synthesis::traits::{AudioBuffer, VoiceConverter};
use navi::synthesis::{NoopVoiceConverter, PiperTtsEngine};
use navi::tools::registry::MockToolRegistry;
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::test]
async fn test_noop_voice_converter_is_exact_passthrough() {
    let conv = NoopVoiceConverter::new();
    let input = AudioBuffer::new(vec![0.1, -0.25, 0.75, 0.0], 22050, 1);
    let out = conv.convert(&input).await.unwrap();
    assert_eq!(out, input);
}

#[test]
fn test_playback_resample_audio_22k_to_48k_preserves_duration() {
    // 1 second of 22050 Hz sine wave
    let input: Vec<f32> = (0..22050)
        .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 22050.0)).sin() * 0.5)
        .collect();
    let out = resample_audio(&input, 22050, 48000);
    assert_eq!(out.len(), 48000);
    // Identity rate is zero-change passthrough
    assert_eq!(resample_audio(&input, 22050, 22050), input);
}

#[tokio::test]
async fn test_no_duplicate_user_turn_when_loading_prior_history_first() {
    let memory = SqliteMemoryStore::in_memory().unwrap();
    memory.add_turn("s1", "user", "Turno anterior").unwrap();
    memory
        .add_turn("s1", "assistant", "Respuesta anterior")
        .unwrap();

    // Correct Phase 1 order: read prior history BEFORE saving current user turn
    let prior_history = memory.get_turns("s1", 10).unwrap();
    memory.add_turn("s1", "user", "Turno actual").unwrap();

    let llm = MockLlmClient::with_default_response("Entendido.");
    let engine = CognitiveEngine::new(llm, MockToolRegistry::new());
    let reply = engine
        .process(&prior_history, "Turno actual")
        .await
        .unwrap();
    assert_eq!(reply, "Entendido.");

    // Verify "Turno actual" was NOT duplicated in messages sent to LLM
    // (1 prior user turn + 1 current user turn = 2 user turns total, not 3)
    assert_eq!(prior_history.len(), 2);
    let requests = engine.llm().recorded_requests();
    assert_eq!(requests.len(), 1);
    let user_turns: Vec<&str> = requests[0]
        .iter()
        .filter(|m| m.role == "user")
        .filter_map(|m| m.content.as_deref())
        .collect();
    assert_eq!(user_turns, vec!["Turno anterior", "Turno actual"]);
}

#[tokio::test]
async fn test_fsm_live_mode_cycle_and_exit() {
    let (mut fsm, mut rx) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);

    // Live mode loops Speaking -> Listening without returning to Idle
    fsm.dispatch(Event::ContinueListening).unwrap();
    assert_eq!(fsm.state(), State::Listening);

    // Next turn finishes in Standby -> returns to Idle
    fsm.dispatch(Event::SpeechEnd).unwrap();
    fsm.dispatch(Event::ResponseReady).unwrap();
    fsm.dispatch(Event::PlaybackComplete).unwrap();
    assert_eq!(fsm.state(), State::Idle);

    // Drain broadcast sequence to ensure deterministic transitions
    let mut seen = Vec::new();
    while let Ok(s) = rx.try_recv() {
        seen.push(s);
    }
    assert_eq!(
        seen,
        vec![
            State::Listening,
            State::Thinking,
            State::Speaking,
            State::Listening,
            State::Thinking,
            State::Speaking,
            State::Idle,
        ]
    );
}

#[test]
fn test_sentence_chunker_handles_spanish_punctuation() {
    let mut chunker = SentenceChunker::new(10);
    let mut emitted = Vec::new();
    for tok in [
        "¡Hola ",
        "Edward! ",
        "Ya revisé ",
        "tus ventanas. ",
        "¿Seguimos?",
    ] {
        emitted.extend(chunker.push(tok));
    }
    if let Some(tail) = chunker.flush() {
        emitted.push(tail);
    }
    assert_eq!(
        emitted,
        vec!["¡Hola Edward!", "Ya revisé tus ventanas.", "¿Seguimos?"]
    );
}

#[tokio::test]
async fn test_real_piper_to_whisper_cli_async_roundtrip_if_installed() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let home = PathBuf::from(home);
    let piper_bin = home.join(".local/opt/piper/piper");
    let piper_model = home.join(".local/share/navi/models/es_MX-claude-high.onnx");
    let whisper_bin = home.join(".local/opt/whisper/bin/whisper-cli");
    let whisper_model = home.join(".local/share/navi/models/ggml-small-q5_1.bin");

    if !piper_bin.exists()
        || !piper_model.exists()
        || !whisper_bin.exists()
        || !whisper_model.exists()
    {
        return; // Local binaries/models not installed in CI runner
    }

    let piper = PiperTtsEngine::new(piper_model.to_string_lossy())
        .with_bin(piper_bin.to_string_lossy())
        .with_length_scale(0.95);
    let speech =
        navi::synthesis::traits::TtsEngine::synthesize(&piper, "Hola Navi, abre la terminal.")
            .await
            .expect("Piper synthesis must succeed");

    // Resample Piper's 22050 Hz output to 16000 Hz for Whisper CLI
    let samples_16k = resample_audio(&speech.samples, speech.sample_rate, 16_000);

    let stt = Arc::new(WhisperCliSttEngine::new(
        &whisper_bin,
        &whisper_model,
        "es",
        8,
        "Navi, Niri, Kitty, Neovim.",
    ));
    let result = stt
        .transcribe(&samples_16k)
        .await
        .expect("WhisperCliSttEngine async transcribe must succeed");

    match result {
        SttResult::Text(text) => {
            let lower = text.to_lowercase();
            assert!(
                lower.contains("navi") || lower.contains("terminal"),
                "Expected Spanish transcript mentioning Navi or terminal, got '{text}'"
            );
        }
        SttResult::NoSpeech => panic!("Expected real speech transcript, got NoSpeech"),
    }
}
