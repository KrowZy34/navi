use navi::cognitive::cloud::{
    HybridLlmClient, HybridVisionClient, OpenAiCompatLlmClient, validate_cloud_base_url,
};
use navi::cognitive::error::CognitiveError;
use navi::cognitive::traits::{ChatMessage, LlmClient, ToolDefinition};
use navi::cognitive::vision::{MockVisionClient, VisionClient};
use navi::config::NaviConfig;
use navi::synthesis::{
    AudioBuffer, MockTtsEngine, NoopVoiceConverter, RvcConverter, VoiceConverter,
    VoiceSynthesisEngine,
};
use navi::tools::audio::{CliMusicRecognizer, MusicToolHandler};
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvVarGuard {
    key: String,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl EnvVarGuard {
    fn set(key: &str, val: &str) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialized via ENV_LOCK and scoped to unique test-only variable names.
        unsafe {
            std::env::set_var(key, val);
        }
        Self {
            key: key.to_string(),
            _lock: lock,
        }
    }

    fn clear(key: &str) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: serialized via ENV_LOCK and scoped to unique test-only variable names.
        unsafe {
            std::env::remove_var(key);
        }
        Self {
            key: key.to_string(),
            _lock: lock,
        }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        // SAFETY: serialized via held _lock guard until drop completes.
        unsafe {
            std::env::remove_var(&self.key);
        }
    }
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_temp_dir(prefix: &str) -> TempDirGuard {
    let uniq = format!(
        "navi_p4_{prefix}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(uniq);
    std::fs::create_dir_all(&dir).unwrap();
    TempDirGuard(dir)
}

fn write_exec_script(dir: &Path, name: &str, content: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, content).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Reads an HTTP/1.1 request (headers + full Content-Length body) from a loopback socket.
async fn read_http_request(stream: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.unwrap_or(0);
        if n == 0 {
            break buf.len();
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let content_len = headers
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0);
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut tmp).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);
    (headers, body)
}

#[tokio::test]
async fn test_identify_music_playerctl_fast_path_songrec_fallback_and_policy_level0() {
    let tmp = make_temp_dir("music");
    let pw_called_marker = tmp.0.join("pw_called");
    let captured_wav_log = tmp.0.join("captured_wav_path");

    // 1. PolicyEngine Level 0 + LiveToolRegistry Safe wiring
    let policy = PolicyEngine::default();
    assert_eq!(
        policy.evaluate("identify_music", "{}").level,
        PolicyLevel::Level0ReadOnly
    );

    // Scenario A: Active playerctl Playing track -> instant source="playerctl", never runs pw-record
    let fake_playerctl_playing = write_exec_script(
        &tmp.0,
        "playerctl_playing.sh",
        "#!/usr/bin/env sh\nprintf 'Playing\\tDaft Punk\\tVoyager\\tDiscovery\\n'\n",
    );
    let fake_pw_record = write_exec_script(
        &tmp.0,
        "pw_record.sh",
        &format!(
            r#"#!/usr/bin/env sh
touch "{marker}"
# Verify portable raw stdout flags (`-a -`) with no unsupported `-n` option
for arg in "$@"; do
  if [ "$arg" = "-n" ] || [ "$arg" = "--sample-count" ]; then
    echo "unsupported option $arg" >&2
    exit 2
  fi
done
# Emit 64 bytes of mono s16le PCM to stdout
printf '1234567890123456789012345678901234567890123456789012345678901234'
"#,
            marker = pw_called_marker.display()
        ),
    );
    let fake_songrec = write_exec_script(
        &tmp.0,
        "songrec.sh",
        &format!(
            r#"#!/usr/bin/env sh
if [ "$1" = "audio-file-to-recognized-song" ] && [ -s "$2" ]; then
  printf '%s' "$2" > "{wav_log}"
  # Verify Navi generated a valid RIFF/WAVE header before invoking songrec
  head -c 4 "$2" | grep -q 'RIFF' || exit 3
  printf '%s\n' '{{"matches":[{{"id":"1"}}],"track":{{"title":"City of Tears","subtitle":"Christopher Larkin","genres":{{"primary":"Soundtrack"}},"sections":[{{"type":"SONG","metadata":[{{"title":"Album","text":"Hollow Knight OST"}},{{"title":"Released","text":"2017"}}]}}]}}}}'
  exit 0
fi
exit 1
"#,
            wav_log = captured_wav_log.display()
        ),
    );

    let rec_a = Arc::new(CliMusicRecognizer::new().with_bins(
        fake_playerctl_playing.to_string_lossy(),
        fake_pw_record.to_string_lossy(),
        fake_songrec.to_string_lossy(),
    ));
    let mut reg = LiveToolRegistry::new().with_policy(policy);
    reg.register_audio_tools(Arc::new(MusicToolHandler::new(rec_a)));
    assert_eq!(reg.classify("identify_music", "{}"), ToolSecurity::Safe);

    let out_a = reg.execute("identify_music", "{}").await.unwrap();
    let json_a: serde_json::Value = serde_json::from_str(&out_a).unwrap();
    assert_eq!(json_a["identified"], true);
    assert_eq!(json_a["source"], "playerctl");
    assert_eq!(json_a["artist"], "Daft Punk");
    assert_eq!(json_a["title"], "Voyager");
    assert!(
        !pw_called_marker.exists(),
        "playerctl fast path must not spawn pw-record"
    );

    // Scenario B: No playerctl metadata -> PipeWire monitor + songrec fallback + RAII WAV cleanup
    let fake_playerctl_empty =
        write_exec_script(&tmp.0, "playerctl_empty.sh", "#!/usr/bin/env sh\nexit 1\n");
    let rec_b = Arc::new(CliMusicRecognizer::new().with_bins(
        fake_playerctl_empty.to_string_lossy(),
        fake_pw_record.to_string_lossy(),
        fake_songrec.to_string_lossy(),
    ));
    let handler_b = MusicToolHandler::new(rec_b);
    let out_b = handler_b
        .identify_music(r#"{"duration_secs":4}"#)
        .await
        .unwrap();
    let json_b: serde_json::Value = serde_json::from_str(&out_b).unwrap();
    assert_eq!(json_b["identified"], true);
    assert_eq!(json_b["source"], "songrec");
    assert_eq!(json_b["title"], "City of Tears");
    assert_eq!(json_b["artist"], "Christopher Larkin");
    assert_eq!(json_b["album"], "Hollow Knight OST");
    assert_eq!(json_b["year"], "2017");
    assert!(pw_called_marker.exists());

    // Captured WAV temp dir MUST be deleted by RAII TempWorkDir immediately after songrec
    let captured_path = std::fs::read_to_string(&captured_wav_log).unwrap();
    assert!(
        !Path::new(captured_path.trim()).exists(),
        "Temporary PipeWire monitor WAV must be removed on exit: {captured_path}"
    );

    // Scenario C: Missing songrec fails fast WITHOUT invoking pw-record
    let _ = std::fs::remove_file(&pw_called_marker);
    let rec_c = Arc::new(CliMusicRecognizer::new().with_bins(
        fake_playerctl_empty.to_string_lossy(),
        fake_pw_record.to_string_lossy(),
        tmp.0.join("nonexistent_songrec").to_string_lossy(),
    ));
    let handler_c = MusicToolHandler::new(rec_c);
    let out_c = handler_c.identify_music("{}").await.unwrap();
    let json_c: serde_json::Value = serde_json::from_str(&out_c).unwrap();
    assert_eq!(json_c["identified"], false);
    assert_eq!(json_c["source"], "unavailable");
    assert!(
        !pw_called_marker.exists(),
        "Must fail fast when songrec is absent instead of recording 6s of audio"
    );

    // Scenario D: Strict argument validation rejects non-object JSON, out-of-range duration_secs, and wrong types
    assert!(handler_c.identify_music("[]").await.is_err());
    assert!(handler_c.identify_music("null").await.is_err());
    assert!(handler_c.identify_music("\"invalid\"").await.is_err());
    assert!(
        handler_c
            .identify_music(r#"{"duration_secs":1}"#)
            .await
            .is_err()
    );
    assert!(
        handler_c
            .identify_music(r#"{"duration_secs":30}"#)
            .await
            .is_err()
    );
    assert!(
        handler_c
            .identify_music(r#"{"duration_secs":-5}"#)
            .await
            .is_err()
    );
    assert!(
        handler_c
            .identify_music(r#"{"force_fingerprint":"yes"}"#)
            .await
            .is_err()
    );

    // Scenario E: Recorder that closes stdout early and sleeps MUST be terminated & reaped within deadline
    let fake_pw_hang = write_exec_script(
        &tmp.0,
        "pw_record_hang.sh",
        "#!/usr/bin/env sh\nexec 1>&-\nexec sleep 30\n",
    );
    let rec_e = Arc::new(CliMusicRecognizer::new().with_bins(
        fake_playerctl_empty.to_string_lossy(),
        fake_pw_hang.to_string_lossy(),
        fake_songrec.to_string_lossy(),
    ));
    let handler_e = MusicToolHandler::new(rec_e);
    let start = std::time::Instant::now();
    let out_e = tokio::time::timeout(
        Duration::from_secs(3),
        handler_e.identify_music(r#"{"duration_secs":3}"#),
    )
    .await
    .expect("identify_music must not hang when recorder closes stdout and stays alive")
    .unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    let json_e: serde_json::Value = serde_json::from_str(&out_e).unwrap();
    assert_eq!(json_e["identified"], false);
}

struct FailingStreamPrimary {
    emit_before_fail: bool,
}

impl LlmClient for FailingStreamPrimary {
    async fn chat_complete(
        &self,
        _msgs: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        Err(CognitiveError::ServiceUnavailable(
            "Local Ollama offline".to_string(),
        ))
    }

    async fn chat_stream(
        &self,
        _msgs: &[ChatMessage],
        _tools: &[ToolDefinition],
        token_tx: mpsc::Sender<String>,
    ) -> Result<ChatMessage, CognitiveError> {
        if self.emit_before_fail {
            let _ = token_tx.send("Parcial local...".to_string()).await;
        }
        Err(CognitiveError::ServiceUnavailable(
            "Local stream dropped".to_string(),
        ))
    }
}

struct HealthyLocalPrimary;

impl LlmClient for HealthyLocalPrimary {
    async fn chat_complete(
        &self,
        _msgs: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ChatMessage, CognitiveError> {
        Ok(ChatMessage::assistant("Respuesta local sin nube."))
    }
}

#[tokio::test]
async fn test_openai_cloud_fallback_chat_stream_multimodal_and_hybrid_escalation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cloud_hits = Arc::new(AtomicUsize::new(0));
    let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));

    let hits_srv = Arc::clone(&cloud_hits);
    let auth_srv = Arc::clone(&seen_auth);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let hits = Arc::clone(&hits_srv);
            let auths = Arc::clone(&auth_srv);
            tokio::spawn(async move {
                let (headers, body) = read_http_request(&mut stream).await;
                hits.fetch_add(1, Ordering::SeqCst);
                if let Some(auth_line) = headers
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                {
                    auths.lock().unwrap().push(auth_line.trim().to_string());
                }
                let path = headers
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let req_json: serde_json::Value =
                    serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
                let is_stream = req_json["stream"].as_bool().unwrap_or(false);
                let has_image = req_json["messages"]
                    .as_array()
                    .is_some_and(|msgs| msgs.iter().any(|m| m["content"].is_array()));

                if path == "/redirect/chat/completions" {
                    let resp = "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://example.invalid/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if path == "/sse-error/chat/completions" {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Parcial \"}}]}\n\n",
                        "data: {\"error\":{\"message\":\"rate limit exceeded\"}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if path == "/sse-interrupted/chat/completions" {
                    let sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_cut\",\"function\":{\"name\":\"execute_terminal_command\"}}]}}]}\n\n";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if is_stream {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Hola \"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"desde la nube.\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else if has_image {
                    let payload = r#"{"choices":[{"message":{"role":"assistant","content":"Veo una terminal Kitty abierta en pantalla."}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else {
                    let payload = r#"{"choices":[{"message":{"role":"assistant","content":"Escalado a nube con éxito."}}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                }
            });
        }
    });

    let env_name = "NAVI_TEST_CLOUD_FALLBACK_KEY_P4";
    let secret = "sk-test-secret-never-log-998877";
    let _guard = EnvVarGuard::set(env_name, secret);

    let cloud =
        OpenAiCompatLlmClient::new(format!("http://{addr}/v1"), "gemini-2.5-flash", env_name)
            .unwrap();

    // Debug output MUST NEVER contain the API key secret
    let dbg = format!("{cloud:?}");
    assert!(!dbg.contains(secret));
    assert!(dbg.contains(env_name));

    // 1. Local-first: when primary succeeds, cloud receives ZERO calls
    let hybrid_local_ok = HybridLlmClient::new(HealthyLocalPrimary, Some(cloud.clone()));
    let local_reply = hybrid_local_ok
        .chat_complete(&[ChatMessage::user("hola")], &[])
        .await
        .unwrap();
    assert_eq!(
        local_reply.content.as_deref(),
        Some("Respuesta local sin nube.")
    );
    assert_eq!(cloud_hits.load(Ordering::SeqCst), 0);

    // 2. When primary fails, HybridLlmClient escalates chat_complete to OpenAI-compatible cloud
    let hybrid_fail = HybridLlmClient::new(
        FailingStreamPrimary {
            emit_before_fail: false,
        },
        Some(cloud.clone()),
    );
    let escalated = hybrid_fail
        .chat_complete(&[ChatMessage::user("necesito ayuda")], &[])
        .await
        .unwrap();
    assert_eq!(
        escalated.content.as_deref(),
        Some("Escalado a nube con éxito.")
    );
    assert_eq!(cloud_hits.load(Ordering::SeqCst), 1);

    // 3. When primary fails BEFORE emitting any token, chat_stream escalates cleanly over SSE
    let (tx, mut rx) = mpsc::channel(16);
    let streamed = hybrid_fail
        .chat_stream(&[ChatMessage::user("stream")], &[], tx)
        .await
        .unwrap();
    let mut chunks = Vec::new();
    while let Some(c) = rx.recv().await {
        chunks.push(c);
    }
    assert_eq!(streamed.content.as_deref(), Some("Hola desde la nube."));
    assert_eq!(chunks.concat(), "Hola desde la nube.");
    assert_eq!(cloud_hits.load(Ordering::SeqCst), 2);

    // 4. When primary fails AFTER emitting partial tokens, HybridLlmClient MUST NOT splice cloud
    let hybrid_partial = HybridLlmClient::new(
        FailingStreamPrimary {
            emit_before_fail: true,
        },
        Some(cloud.clone()),
    );
    let (tx2, mut rx2) = mpsc::channel(16);
    let partial_err = hybrid_partial
        .chat_stream(&[ChatMessage::user("stream")], &[], tx2)
        .await
        .unwrap_err();
    assert!(matches!(partial_err, CognitiveError::ServiceUnavailable(_)));
    assert_eq!(rx2.recv().await.as_deref(), Some("Parcial local..."));
    assert_eq!(
        cloud_hits.load(Ordering::SeqCst),
        2,
        "Must never invoke cloud fallback after partial tokens were emitted"
    );

    // 5. Multimodal Vision escalation: failing local VLM unloads VRAM & escalates to OpenAI vision
    let local_vision = MockVisionClient::with_error(CognitiveError::ServiceUnavailable(
        "qwen3-vl:2b not pulled".to_string(),
    ));
    let hybrid_vision = HybridVisionClient::new(local_vision, Some(cloud.clone()));
    let vision_reply = hybrid_vision
        .analyze_images("¿Qué hay en pantalla?", &["iVBORw0KGgoAAA".to_string()])
        .await
        .unwrap();
    assert_eq!(vision_reply, "Veo una terminal Kitty abierta en pantalla.");
    assert_eq!(cloud_hits.load(Ordering::SeqCst), 3);

    // Verify Bearer header was sent on EVERY cloud request (non-vacuous check!)
    {
        let auths = seen_auth.lock().unwrap();
        assert_eq!(
            auths.len(),
            3,
            "Expected Authorization header on all 3 cloud requests"
        );
        assert!(
            auths
                .iter()
                .all(|h| h.eq_ignore_ascii_case(&format!("authorization: bearer {secret}")))
        );
    }

    // 6. Redirects (307 HTTPS->HTTP downgrade) are rejected without following Location (both new & with_timeout)
    let redirect_client = OpenAiCompatLlmClient::new(
        format!("http://{addr}/redirect"),
        "gemini-2.5-flash",
        env_name,
    )
    .unwrap()
    .with_timeout(Duration::from_secs(5));
    let redir_err = redirect_client
        .chat_complete(&[ChatMessage::user("test")], &[])
        .await
        .unwrap_err();
    assert!(
        redir_err.to_string().contains("307"),
        "Expected redirect refusal HTTP 307, got {redir_err}"
    );

    // 7. Mid-stream SSE error payload returns ServiceUnavailable instead of partial success
    let sse_err_client = OpenAiCompatLlmClient::new(
        format!("http://{addr}/sse-error"),
        "gemini-2.5-flash",
        env_name,
    )
    .unwrap();
    let (tx_err, _rx_err) = mpsc::channel(8);
    let sse_err = sse_err_client
        .chat_stream(&[ChatMessage::user("test")], &[], tx_err)
        .await
        .unwrap_err();
    assert!(matches!(sse_err, CognitiveError::ServiceUnavailable(_)));
    assert!(sse_err.to_string().contains("rate limit exceeded"));

    // 8. Interrupted SSE stream lacking terminal finish_reason MUST fail instead of fabricating tool args `{}`
    let sse_cut_client = OpenAiCompatLlmClient::new(
        format!("http://{addr}/sse-interrupted"),
        "gemini-2.5-flash",
        env_name,
    )
    .unwrap();
    let (tx_cut, _rx_cut) = mpsc::channel(8);
    let sse_cut = sse_cut_client
        .chat_stream(&[ChatMessage::user("test")], &[], tx_cut)
        .await
        .unwrap_err();
    assert!(matches!(sse_cut, CognitiveError::InvalidResponse(_)));

    // 9. Missing API key env var fails cleanly without leaking or hitting network
    drop(_guard);
    let _cleared = EnvVarGuard::clear(env_name);
    let missing_err = cloud
        .chat_complete(&[ChatMessage::user("test")], &[])
        .await
        .unwrap_err();
    assert!(missing_err.to_string().contains(env_name));
    assert!(!missing_err.to_string().contains(secret));

    server.abort();
}

#[tokio::test]
async fn test_rvc_endpoint_http_integration_and_automatic_piper_fallback() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured_rate_header = Arc::new(Mutex::new(None::<String>));
    let rate_srv = Arc::clone(&captured_rate_header);

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let rate_slot = Arc::clone(&rate_srv);
            tokio::spawn(async move {
                let (headers, body) = read_http_request(&mut stream).await;
                let path = headers
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");

                if let Some(rate) = headers.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("x-audio-sample-rate") {
                        Some(v.trim().to_string())
                    } else {
                        None
                    }
                }) {
                    *rate_slot.lock().unwrap() = Some(rate);
                }

                match path {
                    "/ok" => {
                        // Invert phase / scale PCM16 samples to simulate converted voice timbre
                        let mut out = Vec::with_capacity(body.len());
                        for &chunk in body.as_chunks::<2>().0 {
                            let s = i16::from_le_bytes(chunk);
                            let modified = (s / 2).saturating_add(1000);
                            out.extend_from_slice(&modified.to_le_bytes());
                        }
                        let resp_head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nX-Audio-Sample-Rate: 22050\r\nX-Audio-Channels: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            out.len()
                        );
                        let _ = stream.write_all(resp_head.as_bytes()).await;
                        let _ = stream.write_all(&out).await;
                    }
                    "/empty" => {
                        let resp =
                            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    "/odd" => {
                        let resp =
                            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    "/slow" => {
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        let resp =
                            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\0\0";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                    _ => {
                        let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 5\r\nConnection: close\r\n\r\nerror";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                }
            });
        }
    });

    let base_tts = Arc::new(MockTtsEngine::new());
    let base_audio =
        VoiceSynthesisEngine::new(Arc::clone(&base_tts), Arc::new(NoopVoiceConverter::new()))
            .synthesize_speech("Hola Navi")
            .await
            .unwrap();

    // 1. Valid opt-in RVC HTTP endpoint transforms audio and receives sample rate header
    let rvc_ok = Arc::new(RvcConverter::new(format!("http://{addr}/ok")));
    let engine_ok = VoiceSynthesisEngine::new(Arc::clone(&base_tts), rvc_ok);
    let converted = engine_ok.synthesize_speech("Hola Navi").await.unwrap();
    assert_eq!(converted.sample_rate, base_audio.sample_rate);
    assert_eq!(converted.samples.len(), base_audio.samples.len());
    assert_ne!(converted.samples, base_audio.samples);
    assert_eq!(
        captured_rate_header.lock().unwrap().as_deref(),
        Some("22050")
    );

    // 2. Empty, odd-length, HTTP 500, and timed-out RVC endpoints ALL fail converter directly
    // and automatically fall back to exact base Piper CPU TTS audio inside VoiceSynthesisEngine!
    for (route, timeout_ms) in [
        ("/empty", 1500u64),
        ("/odd", 1500u64),
        ("/err500", 1500u64),
        ("/slow", 100u64),
    ] {
        let conv = RvcConverter::new(format!("http://{addr}{route}"))
            .with_timeout(Duration::from_millis(timeout_ms));
        assert!(
            conv.convert(&AudioBuffer::new(vec![0.1; 16], 22050, 1))
                .await
                .is_err(),
            "RvcConverter must return Err for route {route}"
        );

        let engine = VoiceSynthesisEngine::new(Arc::clone(&base_tts), Arc::new(conv));
        let fallback_audio = engine.synthesize_speech("Hola Navi").await.unwrap();
        assert_eq!(
            fallback_audio, base_audio,
            "VoiceSynthesisEngine must fall back cleanly to Piper base audio for route {route}"
        );
    }

    server.abort();
}

#[test]
fn test_config_example_wires_oye_navi_default_and_validates_cloud_and_rvc_urls() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let example_path = manifest_dir.join("config.example.toml");
    let raw = std::fs::read_to_string(&example_path).expect("config.example.toml must exist");
    let cfg = NaviConfig::from_toml_str(&raw, &example_path, Some(Path::new("/home/edward")))
        .expect("config.example.toml must parse and validate cleanly");

    assert_eq!(cfg.wakeword.phrase, "Oye Navi");
    assert_eq!(
        cfg.wakeword.classifier_model,
        PathBuf::from("/home/edward/.local/share/navi/models/wakeword/oye_navi.onnx")
    );
    assert!(cfg.llm.cloud_fallback.is_none());
    assert!(cfg.tts.rvc_endpoint.is_none());

    // Reproducible training script, YAML template, and docs must exist and reference oye_navi.onnx
    let script = std::fs::read_to_string(manifest_dir.join("scripts/train_oye_navi_wakeword.sh"))
        .expect("training script must exist");
    let yaml = std::fs::read_to_string(manifest_dir.join("scripts/oye_navi_training.yaml"))
        .expect("training yaml must exist");
    let doc = std::fs::read_to_string(manifest_dir.join("docs/wakeword_training.md"))
        .expect("training doc must exist");
    assert!(script.contains("oye_navi.onnx"));
    assert!(yaml.contains("model_name: \"oye_navi\""));
    assert!(doc.contains("oye_navi.onnx"));

    // Valid cloud_fallback + rvc_endpoint pass validation
    let valid_ext = r#"
[llm.cloud_fallback]
enabled = true
base_url = "https://generativelanguage.googleapis.com/v1beta/openai"
model = "gemini-2.5-flash"
api_key_env = "NAVI_CLOUD_API_KEY"

[tts]
rvc_endpoint = "http://127.0.0.1:5050/convert"
"#;
    assert!(NaviConfig::from_toml_str(valid_ext, Path::new("ext.toml"), None).is_ok());

    // Plaintext remote HTTP cloud fallback and userinfo loopback spoofing MUST be rejected
    let bad_http_cloud = r#"
[llm.cloud_fallback]
enabled = true
base_url = "http://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "NAVI_CLOUD_API_KEY"
"#;
    assert!(NaviConfig::from_toml_str(bad_http_cloud, Path::new("bad.toml"), None).is_err());
    assert!(validate_cloud_base_url("http://localhost:80@evil.com/v1").is_err());

    let bad_rvc = r#"
[tts]
rvc_endpoint = "ftp://127.0.0.1:5050/convert"
"#;
    assert!(NaviConfig::from_toml_str(bad_rvc, Path::new("bad_rvc.toml"), None).is_err());
}
