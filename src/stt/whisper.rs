use crate::stt::error::SttError;
use crate::stt::traits::{SttEngine, SttResult};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

static TEMP_WAV_SEQ: AtomicU64 = AtomicU64::new(0);

/// Returns `true` if a Whisper transcript represents silence or non-speech markers
/// (including parenthesized/bracketed annotations like `(Portuguesa)`, `(Música)`, `[BLANK_AUDIO]`).
pub fn is_blank_transcript(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }

    // Check if the entire transcript consists solely of Whisper non-speech markers:
    // (...), [...], *...*, or ♪...♪ (possibly repeated and separated by whitespace).
    let mut rest = trimmed;
    let mut saw_marker = false;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let close = match rest.chars().next() {
            Some('(') => ')',
            Some('[') => ']',
            Some('*') => '*',
            Some('♪') => '♪',
            _ => return false,
        };
        let open_len = rest.chars().next().map_or(0, char::len_utf8);
        let after_open = &rest[open_len..];
        let Some(end_idx) = after_open.find(close) else {
            return false;
        };
        saw_marker = true;
        rest = &after_open[end_idx + close.len_utf8()..];
    }

    saw_marker
}

/// Encodes 16 kHz mono `f32` PCM (`[-1.0, 1.0]`) into a standard 16-bit PCM WAV byte vector.
pub fn pcm_to_wav_bytes(audio: &[f32], sample_rate: u32) -> Vec<u8> {
    let mut pcm16 = Vec::with_capacity(audio.len() * 2);
    for &sample in audio {
        let clamped = sample.clamp(-1.0, 1.0);
        let s16 = (clamped * 32767.0) as i16;
        pcm16.extend_from_slice(&s16.to_le_bytes());
    }

    let data_len = pcm16.len() as u32;
    let riff_len = data_len + 36;
    let byte_rate = sample_rate * 2;
    let block_align: u16 = 2;
    let bits_per_sample: u16 = 16;
    let num_channels: u16 = 1;

    let mut wav = Vec::with_capacity(44 + pcm16.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&num_channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm16);
    wav
}

/// Mock STT engine providing deterministic canned responses and silence filtering for TDD.
pub struct MockSttEngine {
    canned_results: Mutex<Vec<Result<SttResult, SttError>>>,
    call_count: AtomicUsize,
    default_text: Option<String>,
}

impl MockSttEngine {
    pub fn new(canned: Vec<Result<SttResult, SttError>>) -> Self {
        Self {
            canned_results: Mutex::new(canned),
            call_count: AtomicUsize::new(0),
            default_text: None,
        }
    }

    pub fn with_default_text(text: impl Into<String>) -> Self {
        Self {
            canned_results: Mutex::new(Vec::new()),
            call_count: AtomicUsize::new(0),
            default_text: Some(text.into()),
        }
    }

    pub fn calls(&self) -> usize {
        self.call_count.load(Ordering::SeqCst)
    }

    /// Evaluates whether an audio buffer is non-speech silence.
    pub fn is_silence(audio: &[f32], threshold: f32) -> bool {
        if audio.is_empty() {
            return true;
        }
        let max_amp = audio.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
        max_amp < threshold
    }
}

impl SttEngine for MockSttEngine {
    async fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError> {
        self.call_count.fetch_add(1, Ordering::SeqCst);

        // REQ-STT-003: Empty audio buffer or fewer than 1,600 samples (100ms at 16kHz)
        if audio.len() < 1600 {
            return Err(SttError::EmptyAudio);
        }

        // Silence rejection
        if Self::is_silence(audio, 0.01) {
            return Ok(SttResult::NoSpeech);
        }

        let mut queue = self.canned_results.lock().unwrap();
        if !queue.is_empty() {
            queue.remove(0)
        } else if let Some(ref text) = self.default_text {
            Ok(SttResult::Text(text.trim().to_string()))
        } else {
            Ok(SttResult::Text("Hola Navi".to_string()))
        }
    }
}

/// Local CPU-only `whisper-cli` STT engine spawning on demand with zero idle VRAM/RAM.
pub struct WhisperCliSttEngine {
    binary_path: PathBuf,
    model_path: PathBuf,
    language: String,
    threads: usize,
    initial_prompt: String,
}

impl WhisperCliSttEngine {
    pub fn new(
        binary_path: impl Into<PathBuf>,
        model_path: impl Into<PathBuf>,
        language: impl Into<String>,
        threads: usize,
        initial_prompt: impl Into<String>,
    ) -> Self {
        Self {
            binary_path: binary_path.into(),
            model_path: model_path.into(),
            language: language.into(),
            threads: threads.max(1),
            initial_prompt: initial_prompt.into(),
        }
    }
}

impl SttEngine for WhisperCliSttEngine {
    async fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError> {
        if audio.len() < 1600 {
            return Err(SttError::EmptyAudio);
        }

        if MockSttEngine::is_silence(audio, 0.01) {
            return Ok(SttResult::NoSpeech);
        }

        if !self.model_path.exists() {
            return Err(SttError::ServiceUnavailable(format!(
                "Whisper model not found: {}",
                self.model_path.display()
            )));
        }

        let wav_bytes = pcm_to_wav_bytes(audio, 16_000);
        let seq = TEMP_WAV_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_wav =
            std::env::temp_dir().join(format!("navi_stt_{}_{}.wav", std::process::id(), seq));

        tokio::fs::write(&tmp_wav, &wav_bytes)
            .await
            .map_err(|e| SttError::TranscriptionFailed(format!("failed to write temp WAV: {e}")))?;

        struct TempFileGuard(PathBuf);
        impl Drop for TempFileGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _guard = TempFileGuard(tmp_wav.clone());

        let threads_str = self.threads.to_string();
        let mut cmd = tokio::process::Command::new(&self.binary_path);
        cmd.args([
            "-m",
            &self.model_path.to_string_lossy(),
            "-l",
            &self.language,
            "-t",
            &threads_str,
            "-bs",
            "1",
            "-bo",
            "1",
            "-nt",
            "--no-prints",
        ]);
        if !self.initial_prompt.trim().is_empty() {
            cmd.args(["--prompt", &self.initial_prompt]);
        }
        cmd.args(["-f", &tmp_wav.to_string_lossy()])
            .kill_on_drop(true);

        let output = cmd
            .output()
            .await
            .map_err(|e| SttError::ServiceUnavailable(format!("whisper-cli spawn failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SttError::TranscriptionFailed(format!(
                "whisper-cli exited with {}: {}",
                output.status,
                stderr.trim()
            )));
        }

        let transcript = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if is_blank_transcript(&transcript) {
            Ok(SttResult::NoSpeech)
        } else {
            Ok(SttResult::Text(transcript))
        }
    }
}

/// Async HTTP Whisper STT client querying a local `whisper-server` inference endpoint.
pub struct WhisperHttpSttEngine {
    endpoint: String,
    language: String,
    initial_prompt: String,
    client: reqwest::Client,
}

impl WhisperHttpSttEngine {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            language: "es".to_string(),
            initial_prompt: "Navi, Niri, Kitty, Neovim, Nobara, Obsidian.".to_string(),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.initial_prompt = prompt.into();
        self
    }
}

impl SttEngine for WhisperHttpSttEngine {
    async fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError> {
        if audio.len() < 1600 {
            return Err(SttError::EmptyAudio);
        }

        if MockSttEngine::is_silence(audio, 0.01) {
            return Ok(SttResult::NoSpeech);
        }

        let wav_bytes = pcm_to_wav_bytes(audio, 16_000);
        let part = reqwest::multipart::Part::bytes(wav_bytes)
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| SttError::TranscriptionFailed(e.to_string()))?;

        let mut form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("language", self.language.clone())
            .text("response_format", "json");
        if !self.initial_prompt.trim().is_empty() {
            form = form.text("prompt", self.initial_prompt.clone());
        }

        let resp = self
            .client
            .post(&self.endpoint)
            .multipart(form)
            .send()
            .await
            .map_err(|e| SttError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(SttError::TranscriptionFailed(format!(
                "HTTP {}",
                resp.status()
            )));
        }

        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| SttError::TranscriptionFailed(e.to_string()))?;

        let text = body["text"].as_str().unwrap_or("").trim().to_string();

        if is_blank_transcript(&text) {
            Ok(SttResult::NoSpeech)
        } else {
            Ok(SttResult::Text(text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mock_stt_transcribe_spanish_speech() {
        let mock = MockSttEngine::with_default_text("  ¡Hola Navi!  ");
        let audio = vec![0.5f32; 16000];
        let result = mock.transcribe(&audio).await.unwrap();
        assert_eq!(result, SttResult::Text("¡Hola Navi!".to_string()));
        assert_eq!(mock.calls(), 1);
    }

    #[tokio::test]
    async fn test_mock_stt_empty_audio_rejection() {
        let mock = MockSttEngine::with_default_text("Hola");
        let empty_audio = vec![];
        let err = mock.transcribe(&empty_audio).await.unwrap_err();
        assert_eq!(err, SttError::EmptyAudio);
    }

    #[tokio::test]
    async fn test_mock_stt_short_audio_rejection() {
        let mock = MockSttEngine::with_default_text("Hola");
        let short_audio = vec![0.5f32; 800];
        let err = mock.transcribe(&short_audio).await.unwrap_err();
        assert_eq!(err, SttError::EmptyAudio);
    }

    #[tokio::test]
    async fn test_mock_stt_silence_returns_no_speech() {
        let mock = MockSttEngine::with_default_text("Hola");
        let silence = vec![0.001f32; 16000];
        let result = mock.transcribe(&silence).await.unwrap();
        assert_eq!(result, SttResult::NoSpeech);
    }

    #[tokio::test]
    async fn test_mock_stt_simulated_failure() {
        let mock = MockSttEngine::new(vec![Err(SttError::TranscriptionFailed(
            "Model out of memory".to_string(),
        ))]);
        let audio = vec![0.8f32; 16000];
        let err = mock.transcribe(&audio).await.unwrap_err();
        assert_eq!(
            err,
            SttError::TranscriptionFailed("Model out of memory".to_string())
        );
    }

    #[tokio::test]
    async fn test_whisper_cli_missing_model_returns_service_unavailable() {
        let cli = WhisperCliSttEngine::new("whisper-cli", "missing_model.bin", "es", 4, "");
        let audio = vec![0.5f32; 16000];
        let err = cli.transcribe(&audio).await.unwrap_err();
        assert!(matches!(err, SttError::ServiceUnavailable(_)));
    }

    #[test]
    fn test_blank_transcript_filter() {
        assert!(is_blank_transcript(""));
        assert!(is_blank_transcript("   "));
        assert!(is_blank_transcript("[BLANK_AUDIO]"));
        assert!(is_blank_transcript("(silencio)"));
        assert!(is_blank_transcript("(Portuguesa)"));
        assert!(is_blank_transcript("[Risas] (Música)"));
        assert!(is_blank_transcript("♪ música ♪"));
        assert!(!is_blank_transcript("Hola Navi"));
        assert!(!is_blank_transcript("Hola (prueba)"));
        assert!(!is_blank_transcript("(Hola) cómo estás"));
    }
}
