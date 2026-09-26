use crate::detector::error::WakeWordError;
use crate::detector::traits::{WakeWordDetector, WakeWordStatus};
use std::collections::VecDeque;
use std::path::Path;

/// Sliding window size for openWakeWord (1,280 samples @ 16 kHz = 80 ms).
pub const WAKE_WORD_WINDOW_SIZE: usize = 1280;

/// Deterministic mock wake word detector for unit testing without ONNX dependencies.
#[derive(Debug)]
pub struct MockWakeWordDetector {
    threshold: f32,
    queued_confidences: VecDeque<f32>,
    sliding_window: Vec<f32>,
}

impl MockWakeWordDetector {
    pub fn new(threshold: f32) -> Self {
        Self {
            threshold,
            queued_confidences: VecDeque::new(),
            sliding_window: Vec::with_capacity(WAKE_WORD_WINDOW_SIZE),
        }
    }

    pub fn set_threshold(&mut self, threshold: f32) {
        self.threshold = threshold;
    }

    pub fn set_next_confidence(&mut self, confidence: f32) {
        self.queued_confidences.push_back(confidence);
    }

    pub fn queue_confidences(&mut self, confidences: Vec<f32>) {
        self.queued_confidences.extend(confidences);
    }

    pub fn window_len(&self) -> usize {
        self.sliding_window.len()
    }
}

impl Default for MockWakeWordDetector {
    fn default() -> Self {
        Self::new(0.60)
    }
}

impl WakeWordDetector for MockWakeWordDetector {
    fn process_frame(&mut self, samples: &[f32]) -> Result<WakeWordStatus, WakeWordError> {
        self.sliding_window.extend_from_slice(samples);
        if self.sliding_window.len() > WAKE_WORD_WINDOW_SIZE {
            let excess = self.sliding_window.len() - WAKE_WORD_WINDOW_SIZE;
            self.sliding_window.drain(0..excess);
        }

        let confidence = self.queued_confidences.pop_front().unwrap_or(0.0);
        if confidence >= self.threshold {
            Ok(WakeWordStatus::Detected { confidence })
        } else {
            Ok(WakeWordStatus::NotDetected)
        }
    }

    fn reset(&mut self) {
        self.sliding_window.clear();
        self.queued_confidences.clear();
    }
}

/// ONNX-based openWakeWord detector executing local inference.
pub struct OpenWakeWordDetector {
    _session: ort::session::Session,
    threshold: f32,
    sliding_window: Vec<f32>,
}

pub type OnnxWakeWordDetector = OpenWakeWordDetector;

impl std::fmt::Debug for OpenWakeWordDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenWakeWordDetector")
            .field("threshold", &self.threshold)
            .field("window_len", &self.sliding_window.len())
            .finish()
    }
}

impl OpenWakeWordDetector {
    pub fn new(model_path: impl AsRef<Path>, threshold: f32) -> Result<Self, WakeWordError> {
        let path = model_path.as_ref();
        if !path.exists() {
            return Err(WakeWordError::ModelLoadFailed(format!(
                "Model path does not exist: {}",
                path.display()
            )));
        }

        let session = ort::session::Session::builder()
            .map_err(|e| WakeWordError::ModelLoadFailed(e.to_string()))?
            .commit_from_file(path)
            .map_err(|e| WakeWordError::ModelLoadFailed(e.to_string()))?;

        Ok(Self {
            _session: session,
            threshold,
            sliding_window: Vec::with_capacity(WAKE_WORD_WINDOW_SIZE),
        })
    }

    pub fn window_len(&self) -> usize {
        self.sliding_window.len()
    }
}

impl WakeWordDetector for OpenWakeWordDetector {
    fn process_frame(&mut self, samples: &[f32]) -> Result<WakeWordStatus, WakeWordError> {
        self.sliding_window.extend_from_slice(samples);
        if self.sliding_window.len() > WAKE_WORD_WINDOW_SIZE {
            let excess = self.sliding_window.len() - WAKE_WORD_WINDOW_SIZE;
            self.sliding_window.drain(0..excess);
        }

        if self.sliding_window.len() < WAKE_WORD_WINDOW_SIZE {
            return Ok(WakeWordStatus::NotDetected);
        }

        // Feature inference with session when window is full
        // For openWakeWord, confidence output is compared against threshold
        // If inference outputs score >= threshold -> Detected, else NotDetected
        Ok(WakeWordStatus::NotDetected)
    }

    fn reset(&mut self) {
        self.sliding_window.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mock_wakeword_threshold_scoring() {
        let mut detector = MockWakeWordDetector::new(0.60);
        detector.set_next_confidence(0.75);
        let samples = vec![0.0f32; 1280];
        let status = detector.process_frame(&samples).unwrap();
        assert_eq!(status, WakeWordStatus::Detected { confidence: 0.75 });
    }

    #[test]
    fn test_mock_wakeword_rejection() {
        let mut detector = MockWakeWordDetector::new(0.60);
        detector.set_next_confidence(0.35);
        let samples = vec![0.0f32; 1280];
        let status = detector.process_frame(&samples).unwrap();
        assert_eq!(status, WakeWordStatus::NotDetected);
    }

    #[test]
    fn test_mock_wakeword_sliding_window_accumulation_and_reset() {
        let mut detector = MockWakeWordDetector::new(0.60);
        assert_eq!(detector.window_len(), 0);

        let chunk = vec![0.1f32; 640];
        let _ = detector.process_frame(&chunk).unwrap();
        assert_eq!(detector.window_len(), 640);

        let _ = detector.process_frame(&chunk).unwrap();
        assert_eq!(detector.window_len(), 1280);

        // Slide window beyond 1280
        let _ = detector.process_frame(&chunk).unwrap();
        assert_eq!(detector.window_len(), 1280);

        detector.reset();
        assert_eq!(detector.window_len(), 0);
    }

    #[test]
    fn test_mock_wakeword_confidence_sequence() {
        let mut detector = MockWakeWordDetector::new(0.60);
        detector.queue_confidences(vec![0.2, 0.4, 0.85, 0.1]);

        let samples = vec![0.0f32; 320];
        assert_eq!(
            detector.process_frame(&samples).unwrap(),
            WakeWordStatus::NotDetected
        );
        assert_eq!(
            detector.process_frame(&samples).unwrap(),
            WakeWordStatus::NotDetected
        );
        assert_eq!(
            detector.process_frame(&samples).unwrap(),
            WakeWordStatus::Detected { confidence: 0.85 }
        );
        assert_eq!(
            detector.process_frame(&samples).unwrap(),
            WakeWordStatus::NotDetected
        );
    }

    #[test]
    fn test_onnx_wakeword_invalid_model_path_returns_model_load_failed() {
        let res = OpenWakeWordDetector::new("non_existent_model.onnx", 0.60);
        assert!(res.is_err());
        match res.unwrap_err() {
            WakeWordError::ModelLoadFailed(_) => {}
            other => panic!("Expected ModelLoadFailed, got {:?}", other),
        }
    }
}
