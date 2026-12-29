use navi::audio::buffer::AudioRingBuffer;
use navi::audio::resampler::Resampler;
use navi::audio::source::{AudioSource, CpalAudioSource, recommended_chunk_size};
use navi::cognitive::OllamaLlmClient;
use navi::cognitive::cloud::{
    ActiveLlmClient, HybridLlmClient, HybridVisionClient, OpenAiCompatLlmClient,
};
use navi::cognitive::consolidator::SessionConsolidator;
use navi::cognitive::engine::CognitiveEngine;
use navi::cognitive::prompt::{PromptBudget, PromptProvider, VaultPromptProvider};
use navi::cognitive::traits::ToolDefinition;
use navi::cognitive::vision::OllamaVisionClient;
use navi::config::{LlmProvider, NaviConfig, SttBackend};
use navi::desktop::atspi::BusctlAtspiClient;
use navi::desktop::disambiguate::TerminalDisambiguator;
use navi::desktop::kitty::CliKittyClient;
use navi::desktop::neovim::UnixNeovimClient;
use navi::desktop::niri::CliNiriClient;
use navi::detector::accumulator::SpeechAccumulator;
use navi::detector::traits::{VadDetector, VadStatus, WakeWordDetector, WakeWordStatus};
use navi::detector::vad::{EnergyVadDetector, SileroVadDetector, VAD_CHUNK_SIZE};
use navi::detector::wakeword::OpenWakeWordDetector;
use navi::fsm::engine::DaemonFsm;
use navi::fsm::state::{Event, State};
use navi::ipc::{IpcCommand, UnixIpcServer};
use navi::memory::sqlite::SqliteMemoryStore;
use navi::memory::traits::MemoryStore;
use navi::memory::vault::NaviVault;
use navi::playback::{AudioSink, CpalAudioSink, PlaybackStatus};
use navi::stt::traits::{SttEngine, SttResult};
use navi::stt::{WhisperCliSttEngine, WhisperHttpSttEngine};
use navi::synthesis::error::SynthesisError;
use navi::synthesis::traits::{AudioBuffer, VoiceConverter};
use navi::synthesis::{NoopVoiceConverter, PiperTtsEngine, RvcConverter, VoiceSynthesisEngine};
use navi::tools::atspi::AtspiToolHandler;
use navi::tools::audio::{CliMusicRecognizer, MusicToolHandler};
use navi::tools::desktop::DesktopToolHandler;
use navi::tools::memory::MemoryToolHandler;
use navi::tools::neovim::NeovimToolHandler;
use navi::tools::policy::{ConfirmationBroker, FsmConfirmationGate, PolicyEngine};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::ToolSecurity;
use navi::tools::vision::VisionToolHandler;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Instant;
use tokio::sync::{Mutex, Notify, mpsc};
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

enum ActiveVad {
    Silero(Box<SileroVadDetector>),
    Energy(EnergyVadDetector),
}

impl ActiveVad {
    fn process_chunk(&mut self, chunk: &[f32; VAD_CHUNK_SIZE]) -> Result<VadStatus, String> {
        match self {
            Self::Silero(v) => v.process_chunk(chunk).map_err(|e| e.to_string()),
            Self::Energy(v) => v.process_chunk(chunk).map_err(|e| e.to_string()),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Silero(v) => v.reset(),
            Self::Energy(v) => v.reset(),
        }
    }
}

enum ActiveStt {
    Cli(WhisperCliSttEngine),
    Http(WhisperHttpSttEngine),
}

impl ActiveStt {
    async fn transcribe(&self, audio: &[f32]) -> Result<SttResult, navi::stt::SttError> {
        match self {
            Self::Cli(cli) => cli.transcribe(audio).await,
            Self::Http(http) => http.transcribe(audio).await,
        }
    }
}

enum ActiveVoiceConverter {
    Noop(NoopVoiceConverter),
    Rvc(RvcConverter),
}

impl VoiceConverter for ActiveVoiceConverter {
    async fn convert(&self, input: &AudioBuffer) -> Result<AudioBuffer, SynthesisError> {
        match self {
            Self::Noop(noop) => noop.convert(input).await,
            Self::Rvc(rvc) => rvc.convert(input).await,
        }
    }
}

async fn cancel_active_turn(slot: &Arc<Mutex<Option<CancellationToken>>>) {
    let mut guard = slot.lock().await;
    if let Some(token) = guard.take() {
        token.cancel();
    }
}

fn spawn_prewarm(
    llm: Arc<ActiveLlmClient>,
    prewarm_enabled: bool,
    live_mode: &Arc<AtomicBool>,
    keep_alive_idle: &str,
    keep_alive_live: &str,
) {
    if !prewarm_enabled {
        return;
    }
    let ttl = if live_mode.load(Ordering::SeqCst) {
        keep_alive_live.to_string()
    } else {
        keep_alive_idle.to_string()
    };
    tokio::spawn(async move {
        if let Err(err) = llm.preload(&ttl).await {
            warn!("Predictive LLM preload failed (non-fatal): {}", err);
        } else {
            info!("Predictive LLM preload ready (keep_alive={})", ttl);
        }
    });
}

const DAEMON_SESSION_ID: &str = "daemon_session_active";

#[derive(Clone)]
struct LiveCloseContext {
    llm: Arc<ActiveLlmClient>,
    consolidator: Arc<SessionConsolidator<ActiveLlmClient>>,
    fsm: Arc<Mutex<DaemonFsm>>,
    live_mode: Arc<AtomicBool>,
    session_epoch: Arc<AtomicU64>,
    unload_enabled: bool,
}

fn should_unload_after_close(
    live_active: bool,
    state: State,
    current_epoch: u64,
    close_epoch: u64,
) -> bool {
    !live_active && state == State::Idle && current_epoch == close_epoch
}

fn spawn_live_session_close(ctx: LiveCloseContext, session_id: &'static str) {
    let close_epoch = ctx.session_epoch.load(Ordering::SeqCst);
    tokio::spawn(async move {
        match ctx.consolidator.consolidate_session(session_id).await {
            Ok(Some(res)) => info!(
                "Live session consolidated (daily={:?}, facts_added={}, traits_added={}, batches={}, up_to_turn={})",
                res.daily_path,
                res.facts_added,
                res.traits_added,
                res.batches_processed,
                res.consolidated_up_to_turn_id
            ),
            Ok(None) => {}
            Err(err) => warn!("Live session consolidation failed (non-fatal): {}", err),
        }
        if ctx.unload_enabled {
            let current_state = ctx.fsm.lock().await.state();
            let live_active = ctx.live_mode.load(Ordering::SeqCst);
            let current_epoch = ctx.session_epoch.load(Ordering::SeqCst);
            if should_unload_after_close(live_active, current_state, current_epoch, close_epoch) {
                if let Err(err) = ctx.llm.unload().await {
                    warn!("Failed to unload LLM VRAM: {}", err);
                } else {
                    info!("LLM unloaded from VRAM (keep_alive=0)");
                }
            } else {
                info!(
                    "Skipping delayed LLM unload because a newer voice/Live session is active (state={:?}, live={}, epoch={}/{}).",
                    current_state, live_active, current_epoch, close_epoch
                );
            }
        }
    });
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (config, config_source) = NaviConfig::load_or_default()?;

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new(format!("{},ort=warn", config.daemon.log_level))
    });
    tracing_subscriber::fmt().with_env_filter(env_filter).init();

    info!("Starting Navi Voice Companion Daemon...");
    match config_source {
        Some(ref path) => info!("Loaded configuration from '{}'", path.display()),
        None => info!("No config file found; using default Navi configuration"),
    }

    // Initialize deterministic state machine and Live conversation mode flag
    let (fsm, mut state_rx) = DaemonFsm::new(32);
    let initial_state = fsm.state();
    let current_state_atomic = Arc::new(AtomicU8::new(state_to_u8(initial_state)));
    let ipc_state_rx = fsm.subscribe();
    let fsm = Arc::new(Mutex::new(fsm));
    let live_mode = Arc::new(AtomicBool::new(false));
    let session_epoch = Arc::new(AtomicU64::new(0));
    info!("FSM initialized in state: {:?}", initial_state);

    // Spawn state change observer and atomic state cache updater
    let atomic_clone = Arc::clone(&current_state_atomic);
    tokio::spawn(async move {
        while let Ok(state) = state_rx.recv().await {
            atomic_clone.store(state_to_u8(state), Ordering::SeqCst);
            info!("State transition broadcast: {:?}", state);
        }
    });

    // Allocate raw ring buffer generous enough for high-rate stereo PipeWire capture
    let raw_capacity = 48_000usize
        .saturating_mul(2)
        .saturating_mul(config.audio.ring_buffer_secs as usize);
    let buffer = AudioRingBuffer::new(raw_capacity);
    let mut rx = buffer.rx;
    let audio_notify = Arc::new(Notify::new());

    // Start lock-free, allocation-free raw audio capture; resampling happens off the RT thread
    let mut source = CpalAudioSource::new(config.audio.input_device.clone());
    let stream_info = match source.start_raw(buffer.tx, Arc::clone(&audio_notify)) {
        Ok(info_cfg) => {
            info!(
                "Raw audio capture started ({} Hz, {} ch; resampling off RT thread)",
                info_cfg.sample_rate, info_cfg.channels
            );
            Some(info_cfg)
        }
        Err(err) => {
            warn!(
                "Could not start audio capture device (headless mode active): {}",
                err
            );
            None
        }
    };

    // Initialize Desktop Automation & PID-matched Terminal Disambiguator
    let niri_client = Arc::new(CliNiriClient::new());
    let kitty_client = Arc::new(CliKittyClient::with_socket_prefix(
        &config.desktop.kitty_socket_prefix,
    ));
    let disambiguator = Arc::new(TerminalDisambiguator::new(
        Arc::clone(&niri_client),
        Arc::clone(&kitty_client),
    ));
    let desktop_handler = Arc::new(DesktopToolHandler::new(
        Arc::clone(&disambiguator),
        Arc::clone(&niri_client),
    ));

    // Cognitive & Memory Subsystem components
    if let Some(parent) = config.memory.sqlite_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let sqlite_path_str = config.memory.sqlite_path.to_string_lossy();
    let memory_store = Arc::new(
        SqliteMemoryStore::new(&sqlite_path_str)
            .unwrap_or_else(|_| SqliteMemoryStore::in_memory().unwrap()),
    );

    // Bootstrap ~/NaviVault (non-overwriting) and run initial incremental FTS5 sync (0 MB VRAM)
    let navi_vault = Arc::new(NaviVault::new(config.memory.vault_path.clone()));
    match navi_vault.bootstrap() {
        Ok(report) => {
            if !report.created_dirs.is_empty() || report.created_personality {
                info!(
                    "Bootstrapped NaviVault at '{}' (created_dirs={:?}, created_personality={})",
                    report.root.display(),
                    report.created_dirs,
                    report.created_personality
                );
            }
            let sync_start = Instant::now();
            match memory_store.sync_vault(&navi_vault) {
                Ok(sync) => info!(
                    "Synced NaviVault FTS5 index in {} ms (added={}, updated={}, removed={}, unchanged={})",
                    sync_start.elapsed().as_millis(),
                    sync.added,
                    sync.updated,
                    sync.removed,
                    sync.unchanged
                ),
                Err(err) => warn!("Initial NaviVault FTS5 sync failed (non-fatal): {}", err),
            }
        }
        Err(err) => warn!(
            "Could not bootstrap NaviVault at '{}' (non-fatal): {}",
            config.memory.vault_path.display(),
            err
        ),
    }

    let stt_engine = Arc::new(match config.stt.backend {
        SttBackend::WhisperCli => ActiveStt::Cli(WhisperCliSttEngine::new(
            &config.stt.binary_path,
            &config.stt.model_path,
            &config.stt.language,
            config.stt.threads,
            &config.stt.initial_prompt,
        )),
        SttBackend::WhisperHttp => {
            let endpoint = config
                .stt
                .http_endpoint
                .as_deref()
                .unwrap_or("http://127.0.0.1:8089/inference");
            ActiveStt::Http(
                WhisperHttpSttEngine::new(endpoint)
                    .with_language(&config.stt.language)
                    .with_prompt(&config.stt.initial_prompt),
            )
        }
    });

    let cloud_fallback_client = match config.llm.cloud_fallback {
        Some(ref cloud) if cloud.enabled => {
            match OpenAiCompatLlmClient::new(&cloud.base_url, &cloud.model, &cloud.api_key_env) {
                Ok(client) => {
                    let client = client.with_temperature(config.llm.temperature);
                    let key_ready = client.resolve_api_key().is_ok();
                    info!(
                        "OpenAI-compatible cloud fallback enabled (model='{}', api_key_env='{}', key_present={})",
                        client.model(),
                        client.api_key_env(),
                        key_ready
                    );
                    Some(client)
                }
                Err(err) => {
                    warn!(
                        "Could not initialize [llm.cloud_fallback] ({}); staying local-only",
                        err
                    );
                    None
                }
            }
        }
        _ => None,
    };

    let llm_client = match config.llm.provider {
        LlmProvider::Ollama => {
            let local = OllamaLlmClient::new(&config.llm.base_url, &config.llm.model)
                .with_num_ctx(config.llm.num_ctx)
                .with_temperature(config.llm.temperature)
                .with_keep_alive(&config.llm.keep_alive_idle);
            match cloud_fallback_client.clone() {
                Some(cloud) => ActiveLlmClient::Hybrid(HybridLlmClient::new(local, Some(cloud))),
                None => ActiveLlmClient::Ollama(local),
            }
        }
        LlmProvider::OpenaiCompatible => {
            let key_env = config
                .llm
                .cloud_fallback
                .as_ref()
                .map(|c| c.api_key_env.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("NAVI_CLOUD_API_KEY");
            let cloud =
                OpenAiCompatLlmClient::new(&config.llm.base_url, &config.llm.model, key_env)?
                    .with_temperature(config.llm.temperature);
            info!(
                "Direct OpenAI-compatible LLM provider active (model='{}', api_key_env='{}')",
                cloud.model(),
                cloud.api_key_env()
            );
            ActiveLlmClient::Cloud(cloud)
        }
    };
    let llm_lifecycle = Arc::new(llm_client.clone());

    // Unix Domain Socket IPC Server (created early so PolicyEngine confirmation gate can broadcast)
    let ipc_server = Arc::new(match config.daemon.socket_path {
        Some(ref path) => UnixIpcServer::new(path.clone()),
        None => UnixIpcServer::with_default_path(),
    });

    let policy_engine = PolicyEngine::new(
        config.policy.safe_terminal_prefixes.clone(),
        config.policy.confirmation_ttl_secs as u64,
    );
    let confirmation_broker = Arc::new(ConfirmationBroker::new());
    let ipc_for_gate = Arc::clone(&ipc_server);
    let confirmation_gate = Arc::new(FsmConfirmationGate::new(
        Arc::clone(&fsm),
        Arc::clone(&confirmation_broker),
        Some(Arc::new(move |ev| ipc_for_gate.broadcast(ev))),
    ));

    let session_consolidator = Arc::new(SessionConsolidator::new(
        llm_lifecycle.as_ref().clone(),
        Arc::clone(&navi_vault),
        Arc::clone(&memory_store),
    ));

    let mut tool_registry = LiveToolRegistry::new().with_policy(policy_engine.clone());
    tool_registry.register_system_tools();
    let music_handler = Arc::new(MusicToolHandler::new(Arc::new(CliMusicRecognizer::new())));
    tool_registry.register_audio_tools(music_handler);
    let memory_handler = Arc::new(MemoryToolHandler::new(
        Arc::clone(&navi_vault),
        Arc::clone(&memory_store),
        config.memory.fts_result_limit,
    ));
    tool_registry.register_memory_tools(memory_handler);
    tool_registry
        .register_session_consolidator(Arc::clone(&session_consolidator), DAEMON_SESSION_ID);
    if config.desktop.niri_enabled {
        tool_registry.register_desktop_tools(Arc::clone(&desktop_handler));
        let atspi_client = Arc::new(BusctlAtspiClient::new());
        let atspi_handler = Arc::new(AtspiToolHandler::new(
            Arc::clone(&niri_client),
            atspi_client,
        ));
        tool_registry.register_atspi_tools(atspi_handler);
    }
    if config.desktop.neovim_enabled {
        let nvim_client = Arc::new(UnixNeovimClient::new());
        let nvim_handler = Arc::new(NeovimToolHandler::new(
            nvim_client,
            Arc::clone(&disambiguator),
        ));
        tool_registry.register_neovim_tools(nvim_handler);
    }
    let cloud_for_vision = match &llm_client {
        ActiveLlmClient::Cloud(c) => Some(c.clone()),
        _ => cloud_fallback_client.clone(),
    };
    if let Some(local_ollama) = llm_lifecycle.local_ollama()
        && let Some(ref vision_model) = config.llm.vision_model
        && !vision_model.trim().is_empty()
    {
        let local_vision = OllamaVisionClient::new(&config.llm.base_url, vision_model.trim())
            .with_primary_llm(Arc::new(local_ollama));
        let hybrid_vision = Arc::new(HybridVisionClient::new(
            local_vision,
            cloud_for_vision.clone(),
        ));
        let vision_handler = Arc::new(VisionToolHandler::new(
            Arc::clone(&niri_client),
            hybrid_vision,
        ));
        tool_registry.register_vision_tools(vision_handler);
        info!(
            "On-demand window vision enabled via '{}' (0 MB idle VRAM, cloud_escalation={})",
            vision_model.trim(),
            cloud_for_vision.is_some()
        );
    } else if let Some(cloud_vision) = cloud_for_vision {
        let vision_handler = Arc::new(VisionToolHandler::new(
            Arc::clone(&niri_client),
            Arc::new(cloud_vision),
        ));
        tool_registry.register_vision_tools(vision_handler);
        info!(
            "On-demand window vision enabled via OpenAI-compatible cloud client (0 MB local VRAM)"
        );
    }

    // Register natural-language Live conversation mode toggle tool
    let live_flag_tool = Arc::clone(&live_mode);
    let epoch_tool = Arc::clone(&session_epoch);
    let llm_tool = Arc::clone(&llm_lifecycle);
    let keep_idle_tool = config.llm.keep_alive_idle.clone();
    let keep_live_tool = config.llm.keep_alive_live.clone();
    tool_registry.register_tool_sync(
        ToolDefinition {
            name: "set_conversation_mode".to_string(),
            description: "Activa o desactiva el modo de conversación continua (live o standby)"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["live", "standby"],
                        "description": "Usa 'live' para seguir conversando sin repetir wake word, o 'standby' para volver a espera"
                    }
                },
                "required": ["mode"]
            }),
        },
        ToolSecurity::Safe,
        move |args| {
            let parsed: serde_json::Value =
                serde_json::from_str(args).map_err(|e| format!("Invalid JSON: {}", e))?;
            match parsed["mode"].as_str() {
                Some("live") => {
                    epoch_tool.fetch_add(1, Ordering::SeqCst);
                    live_flag_tool.store(true, Ordering::SeqCst);
                    llm_tool.set_keep_alive(&keep_live_tool);
                    Ok("Modo conversación continua (Live) activado.".to_string())
                }
                Some("standby") => {
                    live_flag_tool.store(false, Ordering::SeqCst);
                    llm_tool.set_keep_alive(&keep_idle_tool);
                    Ok("Modo espera activado.".to_string())
                }
                _ => Err("Invalid mode: expected 'live' or 'standby'".to_string()),
            }
        },
    );

    let tool_registry = Arc::new(tool_registry);
    let memory_audit: Arc<dyn MemoryStore> = Arc::clone(&memory_store) as Arc<dyn MemoryStore>;
    let prompt_budget = PromptBudget::for_num_ctx(config.llm.num_ctx);
    let prompt_provider: Arc<dyn PromptProvider> = Arc::new(VaultPromptProvider::new(
        Arc::clone(&navi_vault),
        Arc::clone(&memory_store),
        prompt_budget,
        config.memory.fts_result_limit,
    ));
    let cognitive_engine = Arc::new(
        CognitiveEngine::new(llm_client, (*tool_registry).clone())
            .with_policy(policy_engine)
            .with_prompt_provider(prompt_provider)
            .with_confirmation_gate(confirmation_gate)
            .with_memory_audit(memory_audit),
    );

    // Voice Synthesis & Playback Subsystem (Piper CPU -> NoopVoiceConverter by default, optional RVC)
    let tts_engine = Arc::new(
        PiperTtsEngine::new(config.tts.model_path.to_string_lossy())
            .with_bin(config.tts.piper_bin.to_string_lossy())
            .with_length_scale(config.tts.length_scale),
    );
    let voice_converter = Arc::new(match config.tts.rvc_endpoint {
        Some(ref endpoint) if !endpoint.trim().is_empty() => {
            info!("RVC voice conversion enabled at '{}'", endpoint);
            ActiveVoiceConverter::Rvc(RvcConverter::new(endpoint))
        }
        _ => ActiveVoiceConverter::Noop(NoopVoiceConverter::new()),
    });
    let voice_engine = Arc::new(VoiceSynthesisEngine::new(tts_engine, voice_converter));
    let audio_sink = Arc::new(match config.audio.output_device {
        Some(ref dev) if !dev.trim().is_empty() => CpalAudioSink::with_device(dev),
        _ => CpalAudioSink::new(),
    });
    let active_turn_cancel: Arc<Mutex<Option<CancellationToken>>> = Arc::new(Mutex::new(None));

    // Real ONNX Wake Word detector (CPU-only, 0 MB VRAM)
    let mut ww_detector = if config.wakeword.enabled {
        match OpenWakeWordDetector::from_models(
            &config.wakeword.melspectrogram_model,
            &config.wakeword.embedding_model,
            &config.wakeword.classifier_model,
            config.wakeword.threshold,
        ) {
            Ok(det) => {
                info!(
                    "openWakeWord ONNX initialized for '{}' (threshold: {:.2}, CPU-only)",
                    config.wakeword.phrase, config.wakeword.threshold
                );
                Some(det)
            }
            Err(err) => {
                warn!(
                    "openWakeWord models unavailable ({}); voice wake disabled (IPC trigger active)",
                    err
                );
                None
            }
        }
    } else {
        info!("Wake word detection disabled by configuration");
        None
    };

    // Real ONNX Silero VAD v5 detector with explicit fallback to RMS energy VAD
    let max_listening_ms = config.vad.max_listening_secs.saturating_mul(1000);
    let mut vad_detector = match SileroVadDetector::new(
        &config.vad.model_path,
        config.vad.speech_threshold,
        config.vad.silence_timeout_ms,
    ) {
        Ok(silero) => {
            info!(
                "Silero VAD v5 ONNX initialized (threshold: {:.2}, silence: {} ms)",
                config.vad.speech_threshold, config.vad.silence_timeout_ms
            );
            ActiveVad::Silero(Box::new(silero.with_max_listening_ms(max_listening_ms)))
        }
        Err(err) => {
            warn!(
                "Silero VAD ONNX unavailable ({}); falling back to EnergyVadDetector",
                err
            );
            ActiveVad::Energy(
                EnergyVadDetector::new(0.015, config.vad.silence_timeout_ms)
                    .with_max_listening_ms(max_listening_ms),
            )
        }
    };

    let live_close_ctx = LiveCloseContext {
        llm: Arc::clone(&llm_lifecycle),
        consolidator: Arc::clone(&session_consolidator),
        fsm: Arc::clone(&fsm),
        live_mode: Arc::clone(&live_mode),
        session_epoch: Arc::clone(&session_epoch),
        unload_enabled: config.llm.unload_on_live_exit,
    };

    // Inbound IPC Command Handler
    let (ipc_cmd_tx, mut ipc_cmd_rx) = mpsc::channel::<IpcCommand>(32);

    let fsm_cmd = Arc::clone(&fsm);
    let cancel_cmd = Arc::clone(&active_turn_cancel);
    let broker_cmd = Arc::clone(&confirmation_broker);
    let live_cmd = Arc::clone(&live_mode);
    let epoch_cmd = Arc::clone(&session_epoch);
    let llm_cmd = Arc::clone(&llm_lifecycle);
    let close_cmd = live_close_ctx.clone();
    let prewarm_cmd = config.llm.prewarm_on_listening;
    let keep_idle_cmd = config.llm.keep_alive_idle.clone();
    let keep_live_cmd = config.llm.keep_alive_live.clone();

    tokio::spawn(async move {
        while let Some(cmd) = ipc_cmd_rx.recv().await {
            match cmd {
                IpcCommand::TriggerWake => {
                    info!("IPC command 'trigger_wake' received");
                    epoch_cmd.fetch_add(1, Ordering::SeqCst);
                    broker_cmd.cancel_active("trigger_wake_override");
                    cancel_active_turn(&cancel_cmd).await;
                    let mut locked = fsm_cmd.lock().await;
                    if locked.dispatch(Event::WakeWordDetected).is_ok() {
                        spawn_prewarm(
                            Arc::clone(&llm_cmd),
                            prewarm_cmd,
                            &live_cmd,
                            &keep_idle_cmd,
                            &keep_live_cmd,
                        );
                    }
                }
                IpcCommand::Cancel => {
                    info!("IPC command 'cancel' received");
                    let was_live = live_cmd.swap(false, Ordering::SeqCst);
                    llm_cmd.set_keep_alive(&keep_idle_cmd);
                    broker_cmd.cancel_active("ipc_cancel");
                    cancel_active_turn(&cancel_cmd).await;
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
                    drop(locked);
                    if was_live {
                        spawn_live_session_close(close_cmd.clone(), DAEMON_SESSION_ID);
                    }
                }
                IpcCommand::Confirm => {
                    info!("IPC command 'confirm' received");
                    if !broker_cmd.resolve_ipc(None, true, "ipc_confirm") {
                        let mut locked = fsm_cmd.lock().await;
                        let _ = locked.dispatch(Event::Confirmed);
                    }
                }
                IpcCommand::ConfirmAction {
                    action_id,
                    approved,
                } => {
                    info!(
                        "IPC command 'confirm_action' received (action_id={:?}, approved={})",
                        action_id, approved
                    );
                    if !broker_cmd.resolve_ipc(action_id.as_deref(), approved, "dms_popover") {
                        let mut locked = fsm_cmd.lock().await;
                        if locked.state() == State::Confirming {
                            let ev = if approved {
                                Event::Confirmed
                            } else {
                                Event::Rejected
                            };
                            let _ = locked.dispatch(ev);
                        }
                    }
                }
                IpcCommand::SetLiveMode { enabled } => {
                    info!("IPC command 'set_live_mode' received (enabled={})", enabled);
                    if enabled {
                        epoch_cmd.fetch_add(1, Ordering::SeqCst);
                    }
                    live_cmd.store(enabled, Ordering::SeqCst);
                    if enabled {
                        llm_cmd.set_keep_alive(&keep_live_cmd);
                        let mut locked = fsm_cmd.lock().await;
                        if locked.state() == State::Idle
                            && locked.dispatch(Event::WakeWordDetected).is_ok()
                        {
                            spawn_prewarm(
                                Arc::clone(&llm_cmd),
                                prewarm_cmd,
                                &live_cmd,
                                &keep_idle_cmd,
                                &keep_live_cmd,
                            );
                        }
                    } else {
                        llm_cmd.set_keep_alive(&keep_idle_cmd);
                        broker_cmd.cancel_active("live_mode_disabled");
                        cancel_active_turn(&cancel_cmd).await;
                        let mut locked = fsm_cmd.lock().await;
                        let _ = match locked.state() {
                            State::Speaking => locked.dispatch(Event::PlaybackComplete),
                            State::Confirming => locked.dispatch(Event::Rejected),
                            State::Idle => Ok(State::Idle),
                            _ => locked.dispatch(Event::Timeout),
                        };
                        drop(locked);
                        spawn_live_session_close(close_cmd.clone(), DAEMON_SESSION_ID);
                    }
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

    // Event-driven ingestion worker: wakes on Notify (zero 10 ms idle spin),
    // resamples raw PipeWire audio off the RT thread, and orchestrates voice turns.
    let fsm_ingest = Arc::clone(&fsm);
    let stt_ingest = Arc::clone(&stt_engine);
    let cog_ingest = Arc::clone(&cognitive_engine);
    let mem_ingest = Arc::clone(&memory_store);
    let voice_ingest = Arc::clone(&voice_engine);
    let sink_ingest = Arc::clone(&audio_sink);
    let cancel_ingest = Arc::clone(&active_turn_cancel);
    let broker_ingest = Arc::clone(&confirmation_broker);
    let live_ingest = Arc::clone(&live_mode);
    let epoch_ingest = Arc::clone(&session_epoch);
    let llm_ingest = Arc::clone(&llm_lifecycle);
    let close_ingest = live_close_ctx.clone();

    let wake_phrase = config.wakeword.phrase.clone();
    let max_recent_turns = config.memory.max_recent_turns;
    let sentence_streaming = config.tts.sentence_streaming;
    let prewarm_enabled = config.llm.prewarm_on_listening;
    let keep_alive_idle = config.llm.keep_alive_idle.clone();
    let keep_alive_live = config.llm.keep_alive_live.clone();
    let live_idle_timeout =
        std::time::Duration::from_secs(config.live_mode.idle_timeout_secs as u64);
    let barge_in_enabled = config.live_mode.barge_in_enabled;

    let ingestion_worker = tokio::spawn(async move {
        let mut resampler = stream_info.and_then(|cfg| {
            let chunk_size = recommended_chunk_size(cfg.sample_rate);
            match Resampler::new(cfg.sample_rate, cfg.channels, chunk_size) {
                Ok(r) => Some(r),
                Err(err) => {
                    error!("Failed to initialize audio resampler: {}", err);
                    None
                }
            }
        });

        let mut raw_batch = vec![0.0f32; 4096];
        let mut vad_chunk_buffer = Vec::with_capacity(VAD_CHUNK_SIZE * 2);
        let mut accumulator = SpeechAccumulator::default();
        let session_id = DAEMON_SESSION_ID;
        let mut last_state = State::Idle;
        let mut listening_since = Instant::now();
        let mut saw_speech_in_turn = false;
        let confirm_stt_in_flight = Arc::new(AtomicBool::new(false));

        loop {
            audio_notify.notified().await;

            loop {
                let read = AudioRingBuffer::read_samples(&mut rx, &mut raw_batch);
                if read == 0 {
                    break;
                }

                let samples_16k = if let Some(ref mut r) = resampler {
                    match r.resample(&raw_batch[..read]) {
                        Ok(out) => out,
                        Err(err) => {
                            warn!("Audio resampling error: {}", err);
                            continue;
                        }
                    }
                } else {
                    raw_batch[..read].to_vec()
                };

                if samples_16k.is_empty() {
                    continue;
                }

                let current_state = {
                    let locked = fsm_ingest.lock().await;
                    locked.state()
                };

                if last_state != current_state
                    && matches!(current_state, State::Listening | State::Confirming)
                {
                    accumulator.clear();
                    vad_chunk_buffer.clear();
                    vad_detector.reset();
                    listening_since = Instant::now();
                    saw_speech_in_turn = false;
                    confirm_stt_in_flight.store(false, Ordering::SeqCst);
                }
                last_state = current_state;

                match current_state {
                    State::Idle => {
                        if let Some(ref mut detector) = ww_detector
                            && let Ok(WakeWordStatus::Detected { confidence }) =
                                detector.process_frame(&samples_16k)
                        {
                            info!(
                                "Wake word '{}' detected (confidence: {:.2})",
                                wake_phrase, confidence
                            );
                            let mut locked = fsm_ingest.lock().await;
                            if locked.dispatch(Event::WakeWordDetected).is_ok() {
                                epoch_ingest.fetch_add(1, Ordering::SeqCst);
                                spawn_prewarm(
                                    Arc::clone(&llm_ingest),
                                    prewarm_enabled,
                                    &live_ingest,
                                    &keep_alive_idle,
                                    &keep_alive_live,
                                );
                                accumulator.clear();
                                vad_chunk_buffer.clear();
                                vad_detector.reset();
                                listening_since = Instant::now();
                                saw_speech_in_turn = false;
                                last_state = State::Listening;
                            }
                        }
                    }
                    State::Speaking => {
                        if barge_in_enabled
                            && let Some(ref mut detector) = ww_detector
                            && let Ok(WakeWordStatus::Detected { confidence }) =
                                detector.process_frame(&samples_16k)
                        {
                            info!(
                                "Barge-in wake word detected while Speaking (confidence: {:.2}). Halting turn.",
                                confidence
                            );
                            cancel_active_turn(&cancel_ingest).await;
                            let mut locked = fsm_ingest.lock().await;
                            if locked.dispatch(Event::WakeWordDetected).is_ok() {
                                epoch_ingest.fetch_add(1, Ordering::SeqCst);
                                accumulator.clear();
                                vad_chunk_buffer.clear();
                                vad_detector.reset();
                                listening_since = Instant::now();
                                saw_speech_in_turn = false;
                                last_state = State::Listening;
                            }
                        }
                    }
                    State::Listening => {
                        // In Live mode, auto-exit cleanly back to Idle + 0 MB VRAM after idle timeout
                        if live_ingest.load(Ordering::SeqCst)
                            && !saw_speech_in_turn
                            && listening_since.elapsed() >= live_idle_timeout
                        {
                            info!(
                                "Live mode idle timeout reached ({:?}); returning to Idle and unloading VRAM.",
                                live_idle_timeout
                            );
                            live_ingest.store(false, Ordering::SeqCst);
                            llm_ingest.set_keep_alive(&keep_alive_idle);
                            let mut locked = fsm_ingest.lock().await;
                            let _ = locked.dispatch(Event::Timeout);
                            drop(locked);
                            last_state = State::Idle;
                            spawn_live_session_close(close_ingest.clone(), session_id);
                            break;
                        }

                        vad_chunk_buffer.extend_from_slice(&samples_16k);
                        accumulator.push_samples(&samples_16k);

                        while vad_chunk_buffer.len() >= VAD_CHUNK_SIZE {
                            let mut chunk = [0.0f32; VAD_CHUNK_SIZE];
                            chunk.copy_from_slice(&vad_chunk_buffer[..VAD_CHUNK_SIZE]);
                            vad_chunk_buffer.drain(..VAD_CHUNK_SIZE);

                            match vad_detector.process_chunk(&chunk) {
                                Ok(VadStatus::Speech { .. }) => {
                                    saw_speech_in_turn = true;
                                }
                                Ok(VadStatus::Silence {
                                    speech_ended: true, ..
                                }) => {
                                    let speech_samples = accumulator.flush();
                                    if !saw_speech_in_turn {
                                        // In Live mode, keep listening until live_idle_timeout instead
                                        // of prematurely exiting at vad.max_listening_secs.
                                        if live_ingest.load(Ordering::SeqCst)
                                            && listening_since.elapsed() < live_idle_timeout
                                        {
                                            vad_detector.reset();
                                            continue;
                                        }
                                        let was_live = live_ingest.swap(false, Ordering::SeqCst);
                                        llm_ingest.set_keep_alive(&keep_alive_idle);
                                        let mut locked = fsm_ingest.lock().await;
                                        let _ = locked.dispatch(Event::Timeout);
                                        drop(locked);
                                        last_state = State::Idle;
                                        if was_live {
                                            spawn_live_session_close(
                                                close_ingest.clone(),
                                                session_id,
                                            );
                                        }
                                        break;
                                    }

                                    info!(
                                        "Speech boundary detected. Flushing speech buffer ({} samples).",
                                        speech_samples.len()
                                    );
                                    let mut locked = fsm_ingest.lock().await;
                                    if locked.dispatch(Event::SpeechEnd).is_err() {
                                        break;
                                    }
                                    drop(locked);
                                    last_state = State::Thinking;

                                    // Create per-turn CancellationToken cancelling STT + LLM + TTS + playback
                                    let turn_cancel = CancellationToken::new();
                                    {
                                        let mut guard = cancel_ingest.lock().await;
                                        if let Some(prev) = guard.replace(turn_cancel.clone()) {
                                            prev.cancel();
                                        }
                                    }

                                    let fsm_task = Arc::clone(&fsm_ingest);
                                    let stt_task = Arc::clone(&stt_ingest);
                                    let cog_task = Arc::clone(&cog_ingest);
                                    let mem_task = Arc::clone(&mem_ingest);
                                    let voice_task = Arc::clone(&voice_ingest);
                                    let sink_task = Arc::clone(&sink_ingest);
                                    let live_task = Arc::clone(&live_ingest);
                                    let llm_task = Arc::clone(&llm_ingest);
                                    let close_task = close_ingest.clone();
                                    let keep_idle_task = keep_alive_idle.clone();

                                    tokio::spawn(async move {
                                        let stt_res = tokio::select! {
                                            _ = turn_cancel.cancelled() => {
                                                info!("Turn cancelled during STT.");
                                                return;
                                            }
                                            res = stt_task.transcribe(&speech_samples) => res,
                                        };

                                        let transcript = match stt_res {
                                            Ok(SttResult::Text(text)) => text,
                                            Ok(SttResult::NoSpeech) => {
                                                info!("STT detected silence or non-speech.");
                                                if !turn_cancel.is_cancelled() {
                                                    let was_live =
                                                        live_task.swap(false, Ordering::SeqCst);
                                                    llm_task.set_keep_alive(&keep_idle_task);
                                                    let mut locked = fsm_task.lock().await;
                                                    let _ = locked.dispatch(Event::Timeout);
                                                    drop(locked);
                                                    if was_live {
                                                        spawn_live_session_close(
                                                            close_task.clone(),
                                                            session_id,
                                                        );
                                                    }
                                                }
                                                return;
                                            }
                                            Err(e) => {
                                                warn!("STT error: {}", e);
                                                if !turn_cancel.is_cancelled() {
                                                    let was_live =
                                                        live_task.swap(false, Ordering::SeqCst);
                                                    llm_task.set_keep_alive(&keep_idle_task);
                                                    let mut locked = fsm_task.lock().await;
                                                    let _ = locked.dispatch(Event::Timeout);
                                                    drop(locked);
                                                    if was_live {
                                                        spawn_live_session_close(
                                                            close_task.clone(),
                                                            session_id,
                                                        );
                                                    }
                                                }
                                                return;
                                            }
                                        };

                                        info!("Transcript recognized: '{}'", transcript);

                                        // Load prior history BEFORE inserting current user turn (prevents duplicate prompt)
                                        let prior_history = mem_task
                                            .get_turns(session_id, max_recent_turns)
                                            .unwrap_or_default();
                                        let user_turn_id =
                                            mem_task.add_turn(session_id, "user", &transcript).ok();

                                        let was_live_before = live_task.load(Ordering::SeqCst);

                                        // Stream LLM sentences directly into Piper -> CPAL playback
                                        let (sentence_tx, mut sentence_rx) =
                                            mpsc::channel::<String>(16);
                                        let cog_stream = Arc::clone(&cog_task);
                                        let transcript_owned = transcript.clone();
                                        let turn_cancel_llm = turn_cancel.clone();

                                        let llm_handle = tokio::spawn(async move {
                                            tokio::select! {
                                                _ = turn_cancel_llm.cancelled() => Err(navi::cognitive::CognitiveError::InvalidResponse("cancelled".to_string())),
                                                res = async {
                                                    if sentence_streaming {
                                                        cog_stream
                                                            .process_streaming_with_turn_id(
                                                                &prior_history,
                                                                &transcript_owned,
                                                                sentence_tx,
                                                                user_turn_id,
                                                            )
                                                            .await
                                                    } else {
                                                        let full = cog_stream
                                                            .process_with_turn_id(
                                                                &prior_history,
                                                                &transcript_owned,
                                                                user_turn_id,
                                                            )
                                                            .await?;
                                                        let _ = sentence_tx.send(full.clone()).await;
                                                        Ok(full)
                                                    }
                                                } => res,
                                            }
                                        });

                                        let mut entered_speaking = false;
                                        while let Some(sentence) = tokio::select! {
                                            _ = turn_cancel.cancelled() => None,
                                            msg = sentence_rx.recv() => msg,
                                        } {
                                            if turn_cancel.is_cancelled() {
                                                break;
                                            }
                                            let synth_res = tokio::select! {
                                                _ = turn_cancel.cancelled() => break,
                                                res = voice_task.synthesize_speech(&sentence) => res,
                                            };
                                            match synth_res {
                                                Ok(audio) => {
                                                    if !entered_speaking
                                                        && !turn_cancel.is_cancelled()
                                                    {
                                                        let mut locked = fsm_task.lock().await;
                                                        if locked.state() == State::Thinking
                                                            && locked
                                                                .dispatch(Event::ResponseReady)
                                                                .is_ok()
                                                        {
                                                            entered_speaking = true;
                                                        }
                                                    }
                                                    match sink_task
                                                        .play(audio, turn_cancel.clone())
                                                        .await
                                                    {
                                                        Ok(PlaybackStatus::Completed) => {}
                                                        Ok(PlaybackStatus::Cancelled) => {
                                                            info!("Playback cancelled mid-turn.");
                                                            break;
                                                        }
                                                        Err(err) => {
                                                            error!("Playback error: {}", err);
                                                            break;
                                                        }
                                                    }
                                                }
                                                Err(err) => {
                                                    error!("Voice synthesis failed: {}", err);
                                                }
                                            }
                                        }

                                        match llm_handle.await {
                                            Ok(Ok(full_reply)) if !turn_cancel.is_cancelled() => {
                                                let _ = mem_task.add_turn(
                                                    session_id,
                                                    "assistant",
                                                    &full_reply,
                                                );
                                            }
                                            Ok(Err(err)) if !turn_cancel.is_cancelled() => {
                                                error!("LLM cognitive turn failed: {}", err);
                                            }
                                            Err(join_err) if !turn_cancel.is_cancelled() => {
                                                error!(
                                                    "LLM task panicked or aborted: {}",
                                                    join_err
                                                );
                                            }
                                            _ => {}
                                        }

                                        if turn_cancel.is_cancelled() {
                                            return;
                                        }

                                        let is_live_now = live_task.load(Ordering::SeqCst);
                                        let mut trigger_live_close = false;
                                        {
                                            let mut locked = fsm_task.lock().await;
                                            if entered_speaking {
                                                if is_live_now {
                                                    let _ =
                                                        locked.dispatch(Event::ContinueListening);
                                                } else {
                                                    let _ =
                                                        locked.dispatch(Event::PlaybackComplete);
                                                    if was_live_before {
                                                        llm_task.set_keep_alive(&keep_idle_task);
                                                        trigger_live_close = true;
                                                    }
                                                }
                                            } else {
                                                if is_live_now || was_live_before {
                                                    live_task.store(false, Ordering::SeqCst);
                                                    llm_task.set_keep_alive(&keep_idle_task);
                                                    trigger_live_close = true;
                                                }
                                                let _ = locked.dispatch(Event::Timeout);
                                            }
                                        }
                                        if trigger_live_close {
                                            spawn_live_session_close(
                                                close_task.clone(),
                                                session_id,
                                            );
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
                    State::Confirming => {
                        // Voice confirmation window paired with DMS interactive popover (fail-closed)
                        if confirm_stt_in_flight.load(Ordering::SeqCst) {
                            continue;
                        }
                        vad_chunk_buffer.extend_from_slice(&samples_16k);
                        accumulator.push_samples(&samples_16k);

                        while vad_chunk_buffer.len() >= VAD_CHUNK_SIZE {
                            let mut chunk = [0.0f32; VAD_CHUNK_SIZE];
                            chunk.copy_from_slice(&vad_chunk_buffer[..VAD_CHUNK_SIZE]);
                            vad_chunk_buffer.drain(..VAD_CHUNK_SIZE);

                            match vad_detector.process_chunk(&chunk) {
                                Ok(VadStatus::Speech { .. }) => {
                                    saw_speech_in_turn = true;
                                }
                                Ok(VadStatus::Silence {
                                    speech_ended: true, ..
                                }) if saw_speech_in_turn => {
                                    let speech_samples = accumulator.flush();
                                    saw_speech_in_turn = false;
                                    confirm_stt_in_flight.store(true, Ordering::SeqCst);
                                    let stt_conf = Arc::clone(&stt_ingest);
                                    let broker_conf = Arc::clone(&broker_ingest);
                                    let in_flight = Arc::clone(&confirm_stt_in_flight);
                                    tokio::spawn(async move {
                                        match stt_conf.transcribe(&speech_samples).await {
                                            Ok(SttResult::Text(text)) => {
                                                let verdict = broker_conf.resolve_voice(&text);
                                                info!(
                                                    "Voice confirmation transcript '{}' resolved as {:?}",
                                                    text, verdict
                                                );
                                            }
                                            Ok(SttResult::NoSpeech) => {
                                                info!(
                                                    "Confirmation voice window captured no speech; retrying."
                                                );
                                                in_flight.store(false, Ordering::SeqCst);
                                            }
                                            Err(err) => {
                                                warn!("Confirmation voice STT failed: {}", err);
                                                broker_conf.cancel_active("voice_stt_error");
                                            }
                                        }
                                    });
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutdown signal received. Terminating Navi daemon...");
        }
    }

    confirmation_broker.cancel_active("daemon_shutdown");
    cancel_active_turn(&active_turn_cancel).await;
    let _ = ipc_server.stop().await;
    let _ = source.stop();
    ingestion_worker.abort();
    info!("Navi daemon shut down cleanly.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_delayed_live_unload_skips_when_new_session_started() {
        // Still idle at the exact epoch of close -> unload allowed
        assert!(should_unload_after_close(false, State::Idle, 3, 3));
        // A new Live session or wake occurred while consolidation ran -> MUST NOT unload!
        assert!(!should_unload_after_close(true, State::Idle, 3, 3));
        assert!(!should_unload_after_close(false, State::Listening, 3, 3));
        assert!(!should_unload_after_close(false, State::Idle, 4, 3));
    }
}
