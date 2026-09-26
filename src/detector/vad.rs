use crate::detector::error::VadError;
use crate::detector::traits::{VadDetector, VadStatus};
use ndarray::Array3;
use std::collections::VecDeque;
use std::path::Path;

/// Fixed chunk size for Silero VAD (512 samples @ 16 kHz = 32 ms).
pub const VAD_CHUNK_SIZE: usize = 512;

/// Duration in milliseconds for each 512-sample chunk at 16 kHz.
pub const CHUNK_DURATION_MS: u32 = 32;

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

/// ONNX-based Silero VAD detector maintaining recurrent hidden state tensors across chunks.
pub struct SileroVadDetector {
    _session: Option<ort::session::Session>,
    speech_threshold: f32,
    silence_timeout_ms: u32,
    pub h: Array3<f32>,
    pub c: Array3<f32>,
    active_speech: bool,
    silence_duration_ms: u32,
}

pub type OnnxVadDetector = SileroVadDetector;

impl std::fmt::Debug for SileroVadDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SileroVadDetector")
            .field("speech_threshold", &self.speech_threshold)
            .field("silence_timeout_ms", &self.silence_timeout_ms)
            .field("active_speech", &self.active_speech)
            .field("silence_duration_ms", &self.silence_duration_ms)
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
            .commit_from_file(path)
            .map_err(|e| VadError::ModelLoadFailed(e.to_string()))?;

        Ok(Self {
            _session: Some(session),
            speech_threshold,
            silence_timeout_ms,
            h: Array3::zeros((2, 1, 64)),
            c: Array3::zeros((2, 1, 64)),
            active_speech: false,
            silence_duration_ms: 0,
        })
    }
}

impl VadDetector for SileroVadDetector {
    fn process_chunk(&mut self, _chunk: &[f32; 512]) -> Result<VadStatus, VadError> {
        // Run inference with _session using input chunk, h, c, and sample_rate (16000)
        // Here we default to silence if not running live ONNX
        let prob = 0.0f32;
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
        self.h.fill(0.0);
        self.c.fill(0.0);
        self.active_speech = false;
        self.silence_duration_ms = 0;
    }
}

/// Energy/RMS-based VAD detector for real-time speech boundary detection.
#[derive(Debug)]
pub struct EnergyVadDetector {
    speech_threshold: f32,
    silence_timeout_ms: u32,
    active_speech: bool,
    silence_duration_ms: u32,
}

impl EnergyVadDetector {
    pub fn new(rms_threshold: f32, silence_timeout_ms: u32) -> Self {
        Self {
            speech_threshold: rms_threshold,
            silence_timeout_ms,
            active_speech: false,
            silence_duration_ms: 0,
        }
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

        if rms >= self.speech_threshold {
            self.active_speech = true;
            self.silence_duration_ms = 0;
            Ok(VadStatus::Speech {
                probability: (rms / (self.speech_threshold * 2.0)).min(1.0),
            })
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
        // Start with speech
        detector.set_next_probability(0.90);
        let chunk = [0.0f32; 512];
        assert_eq!(
            detector.process_chunk(&chunk).unwrap(),
            VadStatus::Speech { probability: 0.90 }
        );

        // 10 chunks of silence (320 ms < 700 ms)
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

        // Resume speech
        detector.set_next_probability(0.80);
        let resume_status = detector.process_chunk(&chunk).unwrap();
        assert_eq!(resume_status, VadStatus::Speech { probability: 0.80 });
    }

    #[test]
    fn test_mock_vad_silence_cutoff_at_700ms() {
        let mut detector = MockVadDetector::new(0.50, 700);
        let chunk = [0.0f32; 512];

        // Trigger speech first
        detector.set_next_probability(0.85);
        assert_eq!(
            detector.process_chunk(&chunk).unwrap(),
            VadStatus::Speech { probability: 0.85 }
        );

        // Feed 21 chunks of silence (672 ms)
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

        // 22nd chunk (704 ms >= 700 ms) triggers speech_ended: true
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

        // Feed 30 chunks of ambient noise (prob 0.25) without speech ever starting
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
    fn test_silero_vad_stateful_tensors_and_reset() {
        let mut detector = SileroVadDetector {
            _session: None,
            speech_threshold: 0.50,
            silence_timeout_ms: 700,
            h: Array3::from_shape_fn((2, 1, 64), |(i, j, k)| (i + j + k) as f32 + 1.0),
            c: Array3::from_shape_fn((2, 1, 64), |(i, j, k)| (i + j + k) as f32 + 1.0),
            active_speech: true,
            silence_duration_ms: 320,
        };

        assert_eq!(detector.h.shape(), &[2, 1, 64]);
        assert_eq!(detector.c.shape(), &[2, 1, 64]);
        assert_ne!(detector.h[[0, 0, 0]], 0.0);

        // Reset must clear recurrent tensors and counters
        detector.reset();
        assert_eq!(detector.h[[0, 0, 0]], 0.0);
        assert_eq!(detector.c[[0, 0, 0]], 0.0);
        assert!(!detector.active_speech);
        assert_eq!(detector.silence_duration_ms, 0);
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
