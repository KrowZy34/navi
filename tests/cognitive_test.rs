use teto_assistant::cognitive::MockLlmClient;
use teto_assistant::cognitive::engine::CognitiveEngine;
use teto_assistant::cognitive::traits::{ChatMessage, ToolCall};
use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::state::{Event, State};
use teto_assistant::memory::sqlite::SqliteMemoryStore;
use teto_assistant::memory::traits::MemoryStore;
use teto_assistant::stt::MockSttEngine;
use teto_assistant::stt::traits::{SttEngine, SttResult};
use teto_assistant::tools::registry::MockToolRegistry;
use teto_assistant::tools::traits::{ToolRegistry, ToolSecurity};

#[tokio::test]
async fn test_e2e_voice_query_and_reply() {
    let (mut fsm, _rx) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap(); // Idle -> Listening
    fsm.dispatch(Event::SpeechEnd).unwrap(); // Listening -> Thinking

    let stt = MockSttEngine::with_default_text("Hola Teto");
    let speech_audio = vec![0.5f32; 16000];
    let stt_res = stt.transcribe(&speech_audio).unwrap();

    let transcript = match stt_res {
        SttResult::Text(t) => t,
        SttResult::NoSpeech => panic!("Expected text transcript"),
    };

    let memory = SqliteMemoryStore::in_memory().unwrap();
    let turn_id = memory.add_turn("session_1", "user", &transcript).unwrap();
    assert!(turn_id > 0);

    let llm = MockLlmClient::with_default_response("¡Hola! ¿En qué puedo ayudarte?");
    let tools = MockToolRegistry::new();
    let engine = CognitiveEngine::new(llm, tools);

    let history = memory.get_turns("session_1", 10).unwrap();
    let reply = engine.process(&history, &transcript).await.unwrap();

    assert_eq!(reply, "¡Hola! ¿En qué puedo ayudarte?");
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);
}

#[tokio::test]
async fn test_e2e_safe_tool_execution_loop() {
    let memory = SqliteMemoryStore::in_memory().unwrap();

    let tool_call_resp = ChatMessage::assistant_tool_calls(vec![ToolCall {
        id: "call_time".to_string(),
        name: "get_current_time".to_string(),
        arguments: "{}".to_string(),
    }]);
    let final_resp = ChatMessage::assistant("Son las 15:00.");

    let llm = MockLlmClient::new(vec![Ok(tool_call_resp), Ok(final_resp)]);
    let tools = MockToolRegistry::new();
    let engine = CognitiveEngine::new(llm, tools);

    let reply = engine.process(&[], "¿Qué hora es?").await.unwrap();
    assert_eq!(reply, "Son las 15:00.");
    memory.add_turn("session_1", "assistant", &reply).unwrap();

    let turns = memory.get_turns("session_1", 10).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0], ChatMessage::assistant("Son las 15:00."));
}

#[tokio::test]
async fn test_e2e_privileged_confirmation_barrier_confirmed() {
    let (mut fsm, _rx) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    let tools = MockToolRegistry::new();
    let cmd = "sudo pacman -Syu";
    let args = format!("{{\"command\": \"{}\"}}", cmd);

    // Classify command
    let sec = tools.classify("execute_command", &args);
    assert_eq!(sec, ToolSecurity::Privileged);

    // Privileged action triggers ConfirmationRequired
    fsm.dispatch(Event::ConfirmationRequired {
        command: cmd.to_string(),
        target: "System".to_string(),
    })
    .unwrap();
    assert_eq!(fsm.state(), State::Confirming);

    // Verbal confirmation "Sí" -> Event::Confirmed -> State::Thinking
    fsm.dispatch(Event::Confirmed).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    // Execute privileged tool
    let out = tools.execute("execute_command", &args).await.unwrap();
    assert!(out.contains("sudo pacman -Syu"));

    // Complete thinking -> ResponseReady -> Speaking
    fsm.dispatch(Event::ResponseReady).unwrap();
    assert_eq!(fsm.state(), State::Speaking);
}

#[tokio::test]
async fn test_e2e_privileged_confirmation_barrier_rejected() {
    let (mut fsm, _rx) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    let tools = MockToolRegistry::new();
    let cmd = "rm -rf /";
    let args = format!("{{\"command\": \"{}\"}}", cmd);

    assert_eq!(
        tools.classify("execute_command", &args),
        ToolSecurity::Privileged
    );

    fsm.dispatch(Event::ConfirmationRequired {
        command: cmd.to_string(),
        target: "Filesystem".to_string(),
    })
    .unwrap();
    assert_eq!(fsm.state(), State::Confirming);

    // User rejects verbally "No" -> Event::Rejected -> State::Idle
    fsm.dispatch(Event::Rejected).unwrap();
    assert_eq!(fsm.state(), State::Idle);
}

#[tokio::test]
async fn test_e2e_stt_silence_aborts_without_cognitive_query() {
    let (mut fsm, _rx) = DaemonFsm::new(16);
    fsm.dispatch(Event::WakeWordDetected).unwrap();
    fsm.dispatch(Event::SpeechEnd).unwrap();
    assert_eq!(fsm.state(), State::Thinking);

    let stt = MockSttEngine::with_default_text("Hola");
    let silence_audio = vec![0.001f32; 16000]; // Low amplitude silence
    let res = stt.transcribe(&silence_audio).unwrap();
    assert_eq!(res, SttResult::NoSpeech);

    // Silence aborts cognitive pipeline and returns FSM to Idle via error/reset
    // In DaemonFsm, timeout or invalidation can reset, or transition to Idle
    // Notice: From Thinking, if cancelled, Timeout/reset returns to Idle:
    // (Thinking -> ConfirmationRequired -> Timeout -> Idle or custom event)
    assert_eq!(stt.calls(), 1);
}
