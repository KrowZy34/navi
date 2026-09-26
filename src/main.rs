use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use teto_assistant::audio::buffer::AudioRingBuffer;
use teto_assistant::audio::source::{AudioSource, CpalAudioSource};
use teto_assistant::cognitive::OllamaLlmClient;
use teto_assistant::cognitive::engine::CognitiveEngine;
use teto_assistant::desktop::disambiguate::TerminalDisambiguator;
use teto_assistant::desktop::kitty::CliKittyClient;
use teto_assistant::desktop::niri::CliNiriClient;
use teto_assistant::detector::accumulator::SpeechAccumulator;
use teto_assistant::detector::traits::{VadDetector, VadStatus, WakeWordDetector, WakeWordStatus};
use teto_assistant::detector::vad::{EnergyVadDetector, VAD_CHUNK_SIZE};
use teto_assistant::detector::wakeword::MockWakeWordDetector;
use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::state::{Event, State};
use teto_assistant::ipc::{IpcCommand, UnixIpcServer};
use teto_assistant::memory::sqlite::SqliteMemoryStore;
use teto_assistant::memory::traits::MemoryStore;
use teto_assistant::playback::{AudioSink, CpalAudioSink, PlaybackStatus};
use teto_assistant::stt::WhisperHttpSttEngine;
use teto_assistant::stt::traits::{SttEngine, SttResult};
use teto_assistant::synthesis::{MockVoiceConverter, PiperTtsEngine, VoiceSynthesisEngine};
use teto_assistant::tools::registry::MockToolRegistry;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

fn state_to_u8(state: State) -> u8 {
    match state {
        State::Idle => 0,
        State::Listening => 1,
        State::Thinking => 2,
        State::Speaking => 3,
        State::Confirming => 4,
    }
}

fn u8_to_state(val: u8) -> State {
    match val {
        0 => State::Idle,
        1 => State::Listening,
        2 => State::Thinking,
        3 => State::Speaking,
        4 => State::Confirming,
        _ => State::Idle,
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    info!("Starting Kasane Teto Voice Assistant Daemon (KTV-Daemon)...");

    // Initialize deterministic state machine
    let (fsm, mut state_rx) = DaemonFsm::new(32);
    let initial_state = fsm.state();
    let current_state_atomic = Arc::new(AtomicU8::new(state_to_u8(initial_state)));
    let ipc_state_rx = fsm.subscribe();
    let fsm = Arc::new(Mutex::new(fsm));
    info!("FSM initialized in state: {:?}", initial_state);

    // Spawn state change observer and atomic state cache updater
    let atomic_clone = Arc::clone(&current_state_atomic);
    tokio::spawn(async move {
        while let Ok(state) = state_rx.recv().await {
            atomic_clone.store(state_to_u8(state), Ordering::SeqCst);
            info!("State transition broadcast: {:?}", state);
        }
    });

    // Initialize 1-second circular audio buffer (16,000 samples @ 16 kHz)
    let buffer = AudioRingBuffer::new(16_000);
    let mut rx = buffer.rx;

    // Initialize CPAL audio source from default device
    let mut source = CpalAudioSource::new(None);
    match source.start(buffer.tx) {
        Ok(()) => info!("Audio capture pipeline started successfully"),
        Err(err) => warn!(
            "Could not start audio capture device (headless mode active): {}",
            err
        ),
    }

    // Initialize Desktop Automation & Terminal Disambiguator
    let niri_client = Arc::new(CliNiriClient::new());
    let kitty_client = Arc::new(CliKittyClient::new());
    let disambiguator = Arc::new(TerminalDisambiguator::new(
        Arc::clone(&niri_client),
        Arc::clone(&kitty_client),
    ));
    info!("Desktop automation & TerminalDisambiguator initialized");

    // Cognitive Subsystem components
    let memory_store = Arc::new(
        SqliteMemoryStore::new("memory.db")
            .unwrap_or_else(|_| SqliteMemoryStore::in_memory().unwrap()),
    );
    let stt_engine = Arc::new(WhisperHttpSttEngine::new("http://127.0.0.1:8089/inference"));
    let mut tool_registry = MockToolRegistry::new();

    // Register live disambiguator command execution into tool registry
    let dis_clone = Arc::clone(&disambiguator);
    tool_registry.register_tool(
        teto_assistant::tools::desktop::execute_terminal_command_schema(),
        teto_assistant::tools::traits::ToolSecurity::Safe,
        move |args| {
            let dis = Arc::clone(&dis_clone);
            let args_str = args.to_string();
            Box::pin(async move {
                let parsed: serde_json::Value =
                    serde_json::from_str(&args_str).map_err(|e| format!("Invalid JSON: {}", e))?;
                let cmd = parsed["command"]
                    .as_str()
                    .ok_or_else(|| "Missing command".to_string())?;
                let ctx = parsed["context"].as_str();
                dis.execute_command(cmd, ctx)
                    .await
                    .map_err(|e| e.to_string())
            })
        },
    );

    let tool_registry = Arc::new(tool_registry);
    let llm_client = OllamaLlmClient::new("http://127.0.0.1:11434", "qwen2.5:3b");
    let cognitive_engine = Arc::new(CognitiveEngine::new(llm_client, (*tool_registry).clone()));

    // Voice Synthesis & Playback Subsystem
    let home_dir = std::env::var("HOME").unwrap_or_else(|_| "/home/edward".to_string());
    let piper_model = format!(
        "{}/.local/share/teto-assistant/models/es_ES-davefx-medium.onnx",
        home_dir
    );
    let tts_engine = Arc::new(PiperTtsEngine::new(piper_model));
    let rvc_converter = Arc::new(MockVoiceConverter::new());
    let voice_engine = Arc::new(VoiceSynthesisEngine::new(tts_engine, rvc_converter));
    let audio_sink = Arc::new(CpalAudioSink::new());
    let current_playback_cancel: Arc<Mutex<Option<CancellationToken>>> = Arc::new(Mutex::new(None));

    // Phase 6: Unix Domain Socket IPC Server & Inbound Command Handler
    let ipc_server = Arc::new(UnixIpcServer::with_default_path());
    let (ipc_cmd_tx, mut ipc_cmd_rx) = mpsc::channel::<IpcCommand>(32);

    let fsm_cmd = Arc::clone(&fsm);
    let cancel_cmd = Arc::clone(&current_playback_cancel);
    tokio::spawn(async move {
        while let Some(cmd) = ipc_cmd_rx.recv().await {
            match cmd {
                IpcCommand::TriggerWake => {
                    info!("IPC command 'trigger_wake' received");
                    let mut cancel_guard = cancel_cmd.lock().await;
                    if let Some(token) = cancel_guard.take() {
                        token.cancel();
                    }
                    let mut locked = fsm_cmd.lock().await;
                    let _ = locked.dispatch(Event::WakeWordDetected);
                }
                IpcCommand::Cancel => {
                    info!("IPC command 'cancel' received");
                    let mut cancel_guard = cancel_cmd.lock().await;
                    if let Some(token) = cancel_guard.take() {
                        token.cancel();
                    }
                    let mut locked = fsm_cmd.lock().await;
                    match locked.state() {
                        State::Speaking => {
                            let _ = locked.dispatch(Event::PlaybackComplete);
                        }
                        State::Confirming => {
                            let _ = locked.dispatch(Event::Rejected);
                        }
                        _ => {
                            let _ = locked.dispatch(Event::Timeout);
                        }
                    }
                }
                IpcCommand::Confirm => {
                    info!("IPC command 'confirm' received");
                    let mut locked = fsm_cmd.lock().await;
                    let _ = locked.dispatch(Event::Confirmed);
                }
                IpcCommand::GetState => {}
            }
        }
    });

    let atomic_for_ipc = Arc::clone(&current_state_atomic);
    let current_state_fn = Arc::new(move || u8_to_state(atomic_for_ipc.load(Ordering::SeqCst)));
    if let Err(e) = ipc_server
        .start(ipc_cmd_tx, current_state_fn, ipc_state_rx)
        .await
    {
        warn!("Could not start IPC server (desktop widget offline): {}", e);
    }

    // Ingestion worker consuming resampled audio from ring buffer
    let fsm_ingest = Arc::clone(&fsm);
    let stt_ingest = Arc::clone(&stt_engine);
    let cog_ingest = Arc::clone(&cognitive_engine);
    let mem_ingest = Arc::clone(&memory_store);
    let voice_ingest = Arc::clone(&voice_engine);
    let sink_ingest = Arc::clone(&audio_sink);
    let cancel_ingest = Arc::clone(&current_playback_cancel);

    let ingestion_worker = tokio::spawn(async move {
        let mut sample_batch = [0.0f32; 160];
        let mut vad_chunk_buffer = Vec::with_capacity(VAD_CHUNK_SIZE);
        let mut ww_detector = MockWakeWordDetector::new(0.60);
        let mut vad_detector = EnergyVadDetector::new(0.015, 700);
        let mut accumulator = SpeechAccumulator::default();
        let session_id = "daemon_session_active";

        loop {
            let read = AudioRingBuffer::read_samples(&mut rx, &mut sample_batch);
            if read > 0 {
                let current_state = {
                    let locked = fsm_ingest.lock().await;
                    locked.state()
                };

                match current_state {
                    State::Idle => {
                        if let Ok(WakeWordStatus::Detected { confidence }) =
                            ww_detector.process_frame(&sample_batch[..read])
                        {
                            info!(
                                "Wake word 'Oye Teto' detected (confidence: {:.2})",
                                confidence
                            );
                            let mut locked = fsm_ingest.lock().await;
                            let _ = locked.dispatch(Event::WakeWordDetected);
                            accumulator.clear();
                            vad_chunk_buffer.clear();
                            vad_detector.reset();
                        }
                    }
                    State::Speaking => {
                        // Instant Barge-In interruption (<20ms)
                        if let Ok(WakeWordStatus::Detected { confidence }) =
                            ww_detector.process_frame(&sample_batch[..read])
                        {
                            info!(
                                "Barge-in wake word detected while Speaking (confidence: {:.2}). Halting playback.",
                                confidence
                            );
                            let mut cancel_guard = cancel_ingest.lock().await;
                            if let Some(token) = cancel_guard.take() {
                                token.cancel();
                            }
                            let mut locked = fsm_ingest.lock().await;
                            let _ = locked.dispatch(Event::WakeWordDetected);
                            accumulator.clear();
                            vad_chunk_buffer.clear();
                            vad_detector.reset();
                        }
                    }
                    State::Listening => {
                        vad_chunk_buffer.extend_from_slice(&sample_batch[..read]);
                        accumulator.push_samples(&sample_batch[..read]);

                        while vad_chunk_buffer.len() >= VAD_CHUNK_SIZE {
                            let mut chunk = [0.0f32; VAD_CHUNK_SIZE];
                            chunk.copy_from_slice(&vad_chunk_buffer[..VAD_CHUNK_SIZE]);
                            vad_chunk_buffer.drain(..VAD_CHUNK_SIZE);

                            match vad_detector.process_chunk(&chunk) {
                                Ok(VadStatus::Silence {
                                    speech_ended: true, ..
                                }) => {
                                    info!(
                                        "Speech boundary detected (cutoff @ 700ms silence). Flushing speech buffer ({} samples).",
                                        accumulator.len()
                                    );
                                    let speech_samples = accumulator.flush();
                                    let mut locked = fsm_ingest.lock().await;
                                    let _ = locked.dispatch(Event::SpeechEnd);

                                    let fsm_task = Arc::clone(&fsm_ingest);
                                    let stt_task = Arc::clone(&stt_ingest);
                                    let cog_task = Arc::clone(&cog_ingest);
                                    let mem_task = Arc::clone(&mem_ingest);
                                    let voice_task = Arc::clone(&voice_ingest);
                                    let sink_task = Arc::clone(&sink_ingest);
                                    let cancel_task = Arc::clone(&cancel_ingest);

                                    tokio::spawn(async move {
                                        info!("Transcribing speech buffer via SttEngine...");
                                        match stt_task.transcribe(&speech_samples) {
                                            Ok(SttResult::Text(transcript)) => {
                                                info!("Transcript recognized: '{}'", transcript);
                                                let _ = mem_task.add_turn(
                                                    session_id,
                                                    "user",
                                                    &transcript,
                                                );

                                                let history = mem_task
                                                    .get_turns(session_id, 10)
                                                    .unwrap_or_default();

                                                match cog_task.process(&history, &transcript).await
                                                {
                                                    Ok(response) => {
                                                        info!(
                                                            "Cognitive response ready: '{}'. Synthesizing speech...",
                                                            response
                                                        );
                                                        let _ = mem_task.add_turn(
                                                            session_id,
                                                            "assistant",
                                                            &response,
                                                        );

                                                        match voice_task
                                                            .synthesize_speech(&response)
                                                            .await
                                                        {
                                                            Ok(audio) => {
                                                                let mut locked =
                                                                    fsm_task.lock().await;
                                                                let _ = locked
                                                                    .dispatch(Event::ResponseReady);

                                                                let cancel_token =
                                                                    CancellationToken::new();
                                                                {
                                                                    let mut cancel_guard =
                                                                        cancel_task.lock().await;
                                                                    *cancel_guard =
                                                                        Some(cancel_token.clone());
                                                                }

                                                                let fsm_play =
                                                                    Arc::clone(&fsm_task);
                                                                tokio::spawn(async move {
                                                                    match sink_task.play(audio, cancel_token).await {
                                                                        Ok(PlaybackStatus::Completed) => {
                                                                            info!("Playback completed normally. Emitting PlaybackComplete.");
                                                                            let mut locked = fsm_play.lock().await;
                                                                            let _ = locked.dispatch(Event::PlaybackComplete);
                                                                        }
                                                                        Ok(PlaybackStatus::Cancelled) => {
                                                                            info!("Playback cancelled by barge-in.");
                                                                        }
                                                                        Err(err) => {
                                                                            error!("Playback error: {}. Returning to Idle.", err);
                                                                            let mut locked = fsm_play.lock().await;
                                                                            let _ = locked.dispatch(Event::PlaybackComplete);
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                            Err(e) => {
                                                                error!(
                                                                    "Voice synthesis failed: {}. Aborting speech.",
                                                                    e
                                                                );
                                                                let mut locked =
                                                                    fsm_task.lock().await;
                                                                let _ =
                                                                    locked.dispatch(Event::Timeout);
                                                            }
                                                        }
                                                    }
                                                    Err(e) => {
                                                        error!("Cognitive error: {}", e);
                                                        let mut locked = fsm_task.lock().await;
                                                        let _ = locked.dispatch(Event::Timeout);
                                                    }
                                                }
                                            }
                                            Ok(SttResult::NoSpeech) => {
                                                info!(
                                                    "STT detected silence or non-speech. Returning to Idle."
                                                );
                                                let mut locked = fsm_task.lock().await;
                                                let _ = locked.dispatch(Event::Timeout);
                                            }
                                            Err(e) => {
                                                warn!("STT error: {}", e);
                                                let mut locked = fsm_task.lock().await;
                                                let _ = locked.dispatch(Event::Timeout);
                                            }
                                        }
                                    });

                                    break;
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    warn!("VAD processing error: {}", err);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutdown signal received. Terminating KTV-Daemon...");
        }
    }

    let _ = ipc_server.stop().await;
    let _ = source.stop();
    ingestion_worker.abort();
    info!("KTV-Daemon shut down cleanly.");
    Ok(())
}
