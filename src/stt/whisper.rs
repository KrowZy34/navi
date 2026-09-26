use crate::stt::error::SttError;
use crate::stt::traits::{SttEngine, SttResult};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Mock STT engine providing deterministic canned responses and silence filtering for Strict TDD.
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
    fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError> {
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
            Ok(SttResult::Text("Hola Teto".to_string()))
        }
    }
}

/// HTTP-based Whisper STT client querying a local Whisper.cpp or inference server.
pub struct WhisperHttpSttEngine {
    endpoint: String,
    client: reqwest::Client,
}

impl WhisperHttpSttEngine {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
        }
    }
}

fn pcm_to_wav_bytes(audio: &[f32], sample_rate: u32) -> Vec<u8> {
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

impl SttEngine for WhisperHttpSttEngine {
    fn transcribe(&self, audio: &[f32]) -> Result<SttResult, SttError> {
        if audio.len() < 1600 {
            return Err(SttError::EmptyAudio);
        }

        if MockSttEngine::is_silence(audio, 0.01) {
            return Ok(SttResult::NoSpeech);
        }

        let wav_bytes = pcm_to_wav_bytes(audio, 16000);

        let send_req = async {
            let part = reqwest::multipart::Part::bytes(wav_bytes)
                .file_name("audio.wav")
                .mime_str("audio/wav")
                .map_err(|e| SttError::TranscriptionFailed(e.to_string()))?;

            let form = reqwest::multipart::Form::new()
                .part("file", part)
                .text("response_format", "json");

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

            if text.is_empty() {
                Ok(SttResult::NoSpeech)
            } else {
                Ok(SttResult::Text(text))
            }
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            tokio::task::block_in_place(|| handle.block_on(send_req))
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| SttError::ServiceUnavailable(e.to_string()))?;
            rt.block_on(send_req)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_stt_transcribe_spanish_speech() {
        let mock = MockSttEngine::with_default_text("  ¡Hola Teto!  ");
        let audio = vec![0.5f32; 16000]; // 1s speech audio
        let result = mock.transcribe(&audio).unwrap();
        assert_eq!(result, SttResult::Text("¡Hola Teto!".to_string()));
        assert_eq!(mock.calls(), 1);
    }

    #[test]
    fn test_mock_stt_empty_audio_rejection() {
        let mock = MockSttEngine::with_default_text("Hola");
        let empty_audio = vec![];
        let err = mock.transcribe(&empty_audio).unwrap_err();
        assert_eq!(err, SttError::EmptyAudio);
    }

    #[test]
    fn test_mock_stt_short_audio_rejection() {
        let mock = MockSttEngine::with_default_text("Hola");
        let short_audio = vec![0.5f32; 800]; // 50ms audio (< 100ms)
        let err = mock.transcribe(&short_audio).unwrap_err();
        assert_eq!(err, SttError::EmptyAudio);
    }

    #[test]
    fn test_mock_stt_silence_returns_no_speech() {
        let mock = MockSttEngine::with_default_text("Hola");
        let silence = vec![0.001f32; 16000]; // 1s ambient silence (< 0.01 threshold)
        let result = mock.transcribe(&silence).unwrap();
        assert_eq!(result, SttResult::NoSpeech);
    }

    #[test]
    fn test_mock_stt_simulated_failure() {
        let mock = MockSttEngine::new(vec![Err(SttError::TranscriptionFailed(
            "Model out of memory".to_string(),
        ))]);
        let audio = vec![0.8f32; 16000];
        let err = mock.transcribe(&audio).unwrap_err();
        assert_eq!(
            err,
            SttError::TranscriptionFailed("Model out of memory".to_string())
        );
    }
}
