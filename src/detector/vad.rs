use crate::detector::error::VadError;
use crate::detector::traits::{VadDetector, VadStatus};
use ndarray::Array3;
use ort::value::Tensor;
use std::collections::VecDeque;
use std::path::Path;

/// Fixed chunk size for Silero VAD (512 samples @ 16 kHz = 32 ms).
pub const VAD_CHUNK_SIZE: usize = 512;

/// Silero VAD v5 prepends 64 samples of prior audio context at 16 kHz (64 + 512 = 576).
pub const SILERO_CONTEXT_SIZE: usize = 64;

/// Duration in milliseconds for each 512-sample chunk at 16 kHz.
pub const CHUNK_DURATION_MS: u32 = 32;

/// Default maximum listening duration before forcing end-of-speech cutoff (20 seconds).
pub const DEFAULT_MAX_LISTENING_MS: u32 = 20_000;

/// Deterministic mock VAD detector for unit testing without ONNX dependencies.
#[derive(Debug)]
pub struct MockVadDetector {
    speech_threshold: f32,
    silence_timeout_ms: u32,
    queued_probabilities: VecDeque<f32>,
    active_speech: bool,
    silence_duration_ms: u32,
}

impl MockVadDetector {
    pub fn new(speech_threshold: f32, silence_timeout_ms: u32) -> Self {
        Self {
            speech_threshold,
            silence_timeout_ms,
            queued_probabilities: VecDeque::new(),
            active_speech: false,
            silence_duration_ms: 0,
        }
    }

    pub fn set_speech_threshold(&mut self, threshold: f32) {
        self.speech_threshold = threshold;
    }

    pub fn set_silence_timeout_ms(&mut self, timeout_ms: u32) {
        self.silence_timeout_ms = timeout_ms;
    }

    pub fn set_next_probability(&mut self, probability: f32) {
        self.queued_probabilities.push_back(probability);
    }

    pub fn queue_probabilities(&mut self, probabilities: Vec<f32>) {
        self.queued_probabilities.extend(probabilities);
    }

    pub fn is_speech_active(&self) -> bool {
        self.active_speech
    }

    pub fn silence_duration_ms(&self) -> u32 {
        self.silence_duration_ms
    }
}

impl Default for MockVadDetector {
    fn default() -> Self {
        Self::new(0.50, 700)
    }
}

impl VadDetector for MockVadDetector {
    fn process_chunk(&mut self, _chunk: &[f32; 512]) -> Result<VadStatus, VadError> {
        let prob = self.queued_probabilities.pop_front().unwrap_or(0.0);
        if prob >= self.speech_threshold {
            self.active_speech = true;
            self.silence_duration_ms = 0;
            Ok(VadStatus::Speech { probability: prob })
        } else {
            self.silence_duration_ms += CHUNK_DURATION_MS;
            let speech_ended =
                self.active_speech && (self.silence_duration_ms >= self.silence_timeout_ms);
            Ok(VadStatus::Silence {
                duration_ms: self.silence_duration_ms,
                speech_ended,
            })
        }
    }

    fn reset(&mut self) {
        self.active_speech = false;
        self.silence_duration_ms = 0;
        self.queued_probabilities.clear();
    }
}

/// ONNX-based Silero VAD v5 detector maintaining recurrent hidden state (`[2, 1, 128]`)
/// and 64-sample audio context across 512-sample chunks at 16 kHz.
pub struct SileroVadDetector {
    session: Option<ort::session::Session>,
    speech_threshold: f32,
    silence_timeout_ms: u32,
    max_listening_ms: u32,
    pub state: Array3<f32>,
    context: [f32; SILERO_CONTEXT_SIZE],
    active_speech: bool,
    silence_duration_ms: u32,
    total_listening_ms: u32,
}

pub type OnnxVadDetector = SileroVadDetector;

impl std::fmt::Debug for SileroVadDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SileroVadDetector")
            .field("speech_threshold", &self.speech_threshold)
            .field("silence_timeout_ms", &self.silence_timeout_ms)
            .field("max_listening_ms", &self.max_listening_ms)
            .field("active_speech", &self.active_speech)
            .field("silence_duration_ms", &self.silence_duration_ms)
            .field("total_listening_ms", &self.total_listening_ms)
            .finish()
    }
}

impl SileroVadDetector {
    pub fn new(
        model_path: impl AsRef<Path>,
        speech_threshold: f32,
        silence_timeout_ms: u32,
    ) -> Result<Self, VadError> {
        let path = model_path.as_ref();
        if !path.exists() {
            return Err(VadError::ModelLoadFailed(format!(
                "Model path does not exist: {}",
                path.display()
            )));
        }

        let session = ort::session::Session::builder()
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?
            .with_intra_threads(1)
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?
            .commit_from_file(path)
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?;

        Ok(Self {
            session: Some(session),
            speech_threshold,
            silence_timeout_ms,
            max_listening_ms: DEFAULT_MAX_LISTENING_MS,
            state: Array3::zeros((2, 1, 128)),
            context: [0.0; SILERO_CONTEXT_SIZE],
            active_speech: false,
            silence_duration_ms: 0,
            total_listening_ms: 0,
        })
    }

    pub fn with_max_listening_ms(mut self, max_listening_ms: u32) -> Self {
        self.max_listening_ms = max_listening_ms.max(CHUNK_DURATION_MS);
        self
    }

    pub fn is_speech_active(&self) -> bool {
        self.active_speech
    }

    pub fn total_listening_ms(&self) -> u32 {
        self.total_listening_ms
    }

    fn infer_probability(&mut self, chunk: &[f32; VAD_CHUNK_SIZE]) -> Result<f32, VadError> {
        let session = self.session.as_mut().ok_or_else(|| {
            VadError::InferenceError("Silero VAD ONNX session is not initialized".to_string())
        })?;

        let mut input_data = Vec::with_capacity(SILERO_CONTEXT_SIZE + VAD_CHUNK_SIZE);
        input_data.extend_from_slice(&self.context);
        input_data.extend_from_slice(chunk);

        self.context
            .copy_from_slice(&chunk[VAD_CHUNK_SIZE - SILERO_CONTEXT_SIZE..]);

        let state_data: Vec<f32> = self.state.iter().copied().collect();

        let input_tensor = Tensor::from_array(([1usize, input_data.len()], input_data))
            .map_err(|e| VadError::InferenceError(e.to_string()))?;
        let state_tensor = Tensor::from_array(([2usize, 1, 128], state_data))
            .map_err(|e| VadError::InferenceError(e.to_string()))?;
        let sr_tensor = Tensor::from_array((Vec::<usize>::new(), vec![16_000i64]))
            .map_err(|e| VadError::InferenceError(e.to_string()))?;

        let outputs = session
            .run(ort::inputs![
                "input" => input_tensor,
                "state" => state_tensor,
                "sr" => sr_tensor
            ])
            .map_err(|e| VadError::InferenceError(e.to_string()))?;

        let (_, prob_slice) = outputs["output"]
            .try_extract_tensor::<f32>()
            .map_err(|e| VadError::InferenceError(e.to_string()))?;
        let prob = *prob_slice.first().ok_or_else(|| {
            VadError::InferenceError("Silero VAD returned empty output tensor".to_string())
        })?;

        let (_, next_state_slice) = outputs["stateN"]
            .try_extract_tensor::<f32>()
            .map_err(|e| VadError::InferenceError(e.to_string()))?;
        if next_state_slice.len() != self.state.len() {
            return Err(VadError::InferenceError(format!(
                "Unexpected Silero VAD stateN length: got {}, expected {}",
                next_state_slice.len(),
                self.state.len()
            )));
        }
        if let Some(dst) = self.state.as_slice_mut() {
            dst.copy_from_slice(next_state_slice);
        }

        Ok(prob)
    }
}

impl VadDetector for SileroVadDetector {
    fn process_chunk(&mut self, chunk: &[f32; 512]) -> Result<VadStatus, VadError> {
        let prob = self.infer_probability(chunk)?;
        self.total_listening_ms = self.total_listening_ms.saturating_add(CHUNK_DURATION_MS);

        if prob >= self.speech_threshold {
            self.active_speech = true;
            self.silence_duration_ms = 0;
            if self.total_listening_ms >= self.max_listening_ms {
                return Ok(VadStatus::Silence {
                    duration_ms: self.silence_duration_ms,
                    speech_ended: true,
                });
            }
            Ok(VadStatus::Speech { probability: prob })
        } else {
            self.silence_duration_ms = self.silence_duration_ms.saturating_add(CHUNK_DURATION_MS);
            let speech_ended = (self.active_speech
                && self.silence_duration_ms >= self.silence_timeout_ms)
                || (self.total_listening_ms >= self.max_listening_ms);
            Ok(VadStatus::Silence {
                duration_ms: self.silence_duration_ms,
                speech_ended,
            })
        }
    }

    fn reset(&mut self) {
        self.state.fill(0.0);
        self.context.fill(0.0);
        self.active_speech = false;
        self.silence_duration_ms = 0;
        self.total_listening_ms = 0;
    }
}

/// Energy/RMS-based fallback VAD detector when ONNX Silero model is unavailable.
#[derive(Debug)]
pub struct EnergyVadDetector {
    speech_threshold: f32,
    silence_timeout_ms: u32,
    max_listening_ms: u32,
    active_speech: bool,
    silence_duration_ms: u32,
    total_listening_ms: u32,
}

impl EnergyVadDetector {
    pub fn new(rms_threshold: f32, silence_timeout_ms: u32) -> Self {
        Self {
            speech_threshold: rms_threshold,
            silence_timeout_ms,
            max_listening_ms: DEFAULT_MAX_LISTENING_MS,
            active_speech: false,
            silence_duration_ms: 0,
            total_listening_ms: 0,
        }
    }

    pub fn with_max_listening_ms(mut self, max_listening_ms: u32) -> Self {
        self.max_listening_ms = max_listening_ms.max(CHUNK_DURATION_MS);
        self
    }
}

impl Default for EnergyVadDetector {
    fn default() -> Self {
        Self::new(0.015, 700)
    }
}

impl VadDetector for EnergyVadDetector {
    fn process_chunk(&mut self, chunk: &[f32; 512]) -> Result<VadStatus, VadError> {
        let sum_sq: f32 = chunk.iter().map(|&s| s * s).sum();
        let rms = (sum_sq / 512.0).sqrt();
        self.total_listening_ms = self.total_listening_ms.saturating_add(CHUNK_DURATION_MS);

        if rms >= self.speech_threshold {
            self.active_speech = true;
            self.silence_duration_ms = 0;
            if self.total_listening_ms >= self.max_listening_ms {
                return Ok(VadStatus::Silence {
                    duration_ms: self.silence_duration_ms,
                    speech_ended: true,
                });
            }
            Ok(VadStatus::Speech {
                probability: (rms / (self.speech_threshold * 2.0)).min(1.0),
            })
        } else {
            self.silence_duration_ms = self.silence_duration_ms.saturating_add(CHUNK_DURATION_MS);
            let speech_ended = (self.active_speech
                && self.silence_duration_ms >= self.silence_timeout_ms)
                || (self.total_listening_ms >= self.max_listening_ms);
            Ok(VadStatus::Silence {
                duration_ms: self.silence_duration_ms,
                speech_ended,
            })
        }
    }

    fn reset(&mut self) {
        self.active_speech = false;
        self.silence_duration_ms = 0;
        self.total_listening_ms = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_vad_speech_detection() {
        let mut detector = MockVadDetector::new(0.50, 700);
        detector.set_next_probability(0.85);

        let chunk = [0.0f32; 512];
        let status = detector.process_chunk(&chunk).unwrap();
        assert_eq!(status, VadStatus::Speech { probability: 0.85 });
    }

    #[test]
    fn test_mock_vad_silence_below_threshold_tolerates_pause() {
        let mut detector = MockVadDetector::new(0.50, 700);
        detector.set_next_probability(0.90);
        let chunk = [0.0f32; 512];
        assert_eq!(
            detector.process_chunk(&chunk).unwrap(),
            VadStatus::Speech { probability: 0.90 }
        );

        for i in 1..=10 {
            detector.set_next_probability(0.10);
            let status = detector.process_chunk(&chunk).unwrap();
            assert_eq!(
                status,
                VadStatus::Silence {
                    duration_ms: (i * CHUNK_DURATION_MS),
                    speech_ended: false,
                }
            );
        }

        detector.set_next_probability(0.80);
        let resume_status = detector.process_chunk(&chunk).unwrap();
        assert_eq!(resume_status, VadStatus::Speech { probability: 0.80 });
    }

    #[test]
    fn test_mock_vad_silence_cutoff_at_700ms() {
        let mut detector = MockVadDetector::new(0.50, 700);
        let chunk = [0.0f32; 512];

        detector.set_next_probability(0.85);
        assert_eq!(
            detector.process_chunk(&chunk).unwrap(),
            VadStatus::Speech { probability: 0.85 }
        );

        for i in 1..=21 {
            detector.set_next_probability(0.10);
            let status = detector.process_chunk(&chunk).unwrap();
            assert_eq!(
                status,
                VadStatus::Silence {
                    duration_ms: (i * CHUNK_DURATION_MS),
                    speech_ended: false,
                }
            );
        }

        detector.set_next_probability(0.10);
        let final_status = detector.process_chunk(&chunk).unwrap();
        assert_eq!(
            final_status,
            VadStatus::Silence {
                duration_ms: 704,
                speech_ended: true,
            }
        );
    }

    #[test]
    fn test_mock_vad_ambient_noise_without_prior_speech_does_not_end_speech() {
        let mut detector = MockVadDetector::new(0.50, 700);
        let chunk = [0.0f32; 512];

        for _ in 1..=30 {
            detector.set_next_probability(0.25);
            let status = detector.process_chunk(&chunk).unwrap();
            match status {
                VadStatus::Silence { speech_ended, .. } => {
                    assert!(!speech_ended, "Ambient noise should not end speech");
                }
                VadStatus::Speech { .. } => panic!("Expected silence"),
            }
        }
    }

    #[test]
    fn test_silero_vad_v5_stateful_tensors_and_reset() {
        let mut detector = SileroVadDetector {
            session: None,
            speech_threshold: 0.50,
            silence_timeout_ms: 700,
            max_listening_ms: DEFAULT_MAX_LISTENING_MS,
            state: Array3::from_shape_fn((2, 1, 128), |(i, j, k)| (i + j + k) as f32 + 1.0),
            context: [0.5; SILERO_CONTEXT_SIZE],
            active_speech: true,
            silence_duration_ms: 320,
            total_listening_ms: 640,
        };

        assert_eq!(detector.state.shape(), &[2, 1, 128]);
        assert_ne!(detector.state[[0, 0, 0]], 0.0);

        detector.reset();
        assert_eq!(detector.state[[0, 0, 0]], 0.0);
        assert_eq!(detector.context[0], 0.0);
        assert!(!detector.active_speech);
        assert_eq!(detector.silence_duration_ms, 0);
        assert_eq!(detector.total_listening_ms, 0);
    }

    #[test]
    fn test_silero_vad_uninitialized_session_returns_error() {
        let mut detector = SileroVadDetector {
            session: None,
            speech_threshold: 0.50,
            silence_timeout_ms: 700,
            max_listening_ms: DEFAULT_MAX_LISTENING_MS,
            state: Array3::zeros((2, 1, 128)),
            context: [0.0; SILERO_CONTEXT_SIZE],
            active_speech: false,
            silence_duration_ms: 0,
            total_listening_ms: 0,
        };
        let chunk = [0.0f32; 512];
        assert!(matches!(
            detector.process_chunk(&chunk),
            Err(VadError::InferenceError(_))
        ));
    }

    #[test]
    fn test_silero_vad_invalid_model_path_returns_model_load_failed() {
        let res = SileroVadDetector::new("non_existent_vad.onnx", 0.50, 700);
        assert!(res.is_err());
        match res.unwrap_err() {
            VadError::ModelLoadFailed(_) => {}
            other => panic!("Expected ModelLoadFailed, got {:?}", other),
        }
    }
}
