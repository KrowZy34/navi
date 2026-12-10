use crate::detector::error::WakeWordError;
use crate::detector::traits::{WakeWordDetector, WakeWordStatus};
use ort::value::Tensor;
use std::collections::VecDeque;
use std::path::Path;

/// Streaming step size for openWakeWord (1,280 samples @ 16 kHz = 80 ms).
pub const WAKE_WORD_WINDOW_SIZE: usize = 1280;

/// Context lookback samples prepended before melspectrogram STFT (3 * 160 = 480 samples).
const MEL_CONTEXT_SAMPLES: usize = 480;
/// Number of mel frequency bins produced per frame by openWakeWord's melspectrogram.onnx.
const MEL_BINS: usize = 32;
/// Rolling window of mel frames required by embedding_model.onnx ([1, 76, 32, 1]).
const MEL_WINDOW_FRAMES: usize = 76;
/// Stride in mel frames between consecutive embedding inferences (8 frames = 80 ms).
const MEL_STEP_FRAMES: usize = 8;
/// Maximum retained mel history frames.
const MAX_MEL_HISTORY: usize = 970;
/// Embedding vector size produced by embedding_model.onnx ([1, 1, 1, 96]).
const EMBEDDING_DIM: usize = 96;
/// Rolling window of embeddings fed into wake word classifiers ([1, 16, 96]).
const EMBEDDING_WINDOW: usize = 16;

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

/// Real CPU-only 3-stage openWakeWord ONNX detector:
/// `melspectrogram.onnx` -> `embedding_model.onnx` -> wake word classifier `.onnx`.
pub struct OpenWakeWordDetector {
    melspec_session: ort::session::Session,
    embedding_session: ort::session::Session,
    classifier_session: ort::session::Session,
    threshold: f32,
    pending_audio: Vec<f32>,
    mel_context: [f32; MEL_CONTEXT_SAMPLES],
    mel_buffer: VecDeque<[f32; MEL_BINS]>,
    mel_frames_since_embed: usize,
    embedding_buffer: VecDeque<[f32; EMBEDDING_DIM]>,
    last_score: f32,
}

pub type OnnxWakeWordDetector = OpenWakeWordDetector;

impl std::fmt::Debug for OpenWakeWordDetector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenWakeWordDetector")
            .field("threshold", &self.threshold)
            .field("pending_audio_len", &self.pending_audio.len())
            .field("mel_frames", &self.mel_buffer.len())
            .field("embeddings", &self.embedding_buffer.len())
            .field("last_score", &self.last_score)
            .finish()
    }
}

fn load_cpu_session(path: &Path, label: &str) -> Result<ort::session::Session, WakeWordError> {
    if !path.exists() {
        return Err(WakeWordError::ModelLoadFailed(format!(
            "{label} model path does not exist: {}",
            path.display()
        )));
    }
    ort::session::Session::builder()
        .map_err(|e| WakeWordError::ModelLoadFailed(e.to_string()))?
        .with_intra_threads(1)
        .map_err(|e| WakeWordError::ModelLoadFailed(e.to_string()))?
        .commit_from_file(path)
        .map_err(|e| WakeWordError::ModelLoadFailed(format!("{label}: {e}")))
}

impl OpenWakeWordDetector {
    /// Loads the 3-stage openWakeWord ONNX pipeline from explicit model paths.
    pub fn from_models(
        melspec_path: impl AsRef<Path>,
        embedding_path: impl AsRef<Path>,
        classifier_path: impl AsRef<Path>,
        threshold: f32,
    ) -> Result<Self, WakeWordError> {
        let melspec_session = load_cpu_session(melspec_path.as_ref(), "melspectrogram")?;
        let embedding_session = load_cpu_session(embedding_path.as_ref(), "embedding_model")?;
        let classifier_session = load_cpu_session(classifier_path.as_ref(), "classifier")?;

        Ok(Self {
            melspec_session,
            embedding_session,
            classifier_session,
            threshold,
            pending_audio: Vec::with_capacity(WAKE_WORD_WINDOW_SIZE * 2),
            mel_context: [0.0; MEL_CONTEXT_SAMPLES],
            mel_buffer: VecDeque::with_capacity(MAX_MEL_HISTORY),
            mel_frames_since_embed: 0,
            embedding_buffer: VecDeque::with_capacity(EMBEDDING_WINDOW),
            last_score: 0.0,
        })
    }

    /// Convenience constructor resolving sibling `melspectrogram.onnx` and `embedding_model.onnx`
    /// in the same directory as `classifier_path`.
    pub fn new(classifier_path: impl AsRef<Path>, threshold: f32) -> Result<Self, WakeWordError> {
        let cls = classifier_path.as_ref();
        let parent = cls.parent().unwrap_or_else(|| Path::new("."));
        Self::from_models(
            parent.join("melspectrogram.onnx"),
            parent.join("embedding_model.onnx"),
            cls,
            threshold,
        )
    }

    pub fn window_len(&self) -> usize {
        self.pending_audio.len()
    }

    pub fn last_score(&self) -> f32 {
        self.last_score
    }

    pub fn embedding_count(&self) -> usize {
        self.embedding_buffer.len()
    }

    fn process_step(&mut self, chunk: &[f32]) -> Result<Option<f32>, WakeWordError> {
        // 1. Scale [-1.0, 1.0] f32 audio into int16-range float32 with 480-sample context lookback
        let mut mel_input = Vec::with_capacity(MEL_CONTEXT_SAMPLES + chunk.len());
        mel_input.extend_from_slice(&self.mel_context);
        for &s in chunk {
            mel_input.push((s.clamp(-1.0, 1.0)) * 32767.0);
        }
        let tail_start = mel_input.len() - MEL_CONTEXT_SAMPLES;
        self.mel_context.copy_from_slice(&mel_input[tail_start..]);

        let mel_tensor = Tensor::from_array(([1usize, mel_input.len()], mel_input))
            .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
        let mel_outputs = self
            .melspec_session
            .run(ort::inputs![mel_tensor])
            .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
        let (_, mel_slice) = mel_outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;

        // Apply openWakeWord mel normalization (x / 10.0 + 2.0) and push 32-bin frames
        let frame_count = mel_slice.len() / MEL_BINS;
        for f in 0..frame_count {
            let mut frame = [0.0f32; MEL_BINS];
            let base = f * MEL_BINS;
            for bin in 0..MEL_BINS {
                frame[bin] = mel_slice[base + bin] / 10.0 + 2.0;
            }
            if self.mel_buffer.len() >= MAX_MEL_HISTORY {
                self.mel_buffer.pop_front();
            }
            self.mel_buffer.push_back(frame);
            self.mel_frames_since_embed += 1;
        }

        // 2. Run embedding_model.onnx every MEL_STEP_FRAMES (8) once 76 mel frames are buffered
        let mut max_score: Option<f32> = None;
        while self.mel_frames_since_embed >= MEL_STEP_FRAMES
            && self.mel_buffer.len() >= MEL_WINDOW_FRAMES
        {
            self.mel_frames_since_embed -= MEL_STEP_FRAMES;

            let start = self.mel_buffer.len() - MEL_WINDOW_FRAMES;
            let mut emb_input = Vec::with_capacity(MEL_WINDOW_FRAMES * MEL_BINS);
            for frame in self.mel_buffer.iter().skip(start) {
                emb_input.extend_from_slice(frame);
            }

            let emb_tensor =
                Tensor::from_array(([1usize, MEL_WINDOW_FRAMES, MEL_BINS, 1], emb_input))
                    .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
            let emb_outputs = self
                .embedding_session
                .run(ort::inputs![emb_tensor])
                .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
            let (_, emb_slice) = emb_outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;

            if emb_slice.len() < EMBEDDING_DIM {
                return Err(WakeWordError::InferenceError(format!(
                    "Unexpected embedding output length: got {}, expected {}",
                    emb_slice.len(),
                    EMBEDDING_DIM
                )));
            }

            let mut embedding = [0.0f32; EMBEDDING_DIM];
            embedding.copy_from_slice(&emb_slice[..EMBEDDING_DIM]);
            if self.embedding_buffer.len() >= EMBEDDING_WINDOW {
                self.embedding_buffer.pop_front();
            }
            self.embedding_buffer.push_back(embedding);

            // 3. Run wake word classifier once 16 embeddings are accumulated ([1, 16, 96])
            if self.embedding_buffer.len() == EMBEDDING_WINDOW {
                let mut cls_input = Vec::with_capacity(EMBEDDING_WINDOW * EMBEDDING_DIM);
                for emb in &self.embedding_buffer {
                    cls_input.extend_from_slice(emb);
                }

                let cls_tensor =
                    Tensor::from_array(([1usize, EMBEDDING_WINDOW, EMBEDDING_DIM], cls_input))
                        .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
                let cls_outputs = self
                    .classifier_session
                    .run(ort::inputs![cls_tensor])
                    .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;
                let (_, score_slice) = cls_outputs[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| WakeWordError::InferenceError(e.to_string()))?;

                if let Some(&score) = score_slice.first() {
                    self.last_score = score;
                    max_score = Some(max_score.map_or(score, |prev| prev.max(score)));
                }
            }
        }

        Ok(max_score)
    }
}

impl WakeWordDetector for OpenWakeWordDetector {
    fn process_frame(&mut self, samples: &[f32]) -> Result<WakeWordStatus, WakeWordError> {
        self.pending_audio.extend_from_slice(samples);

        let mut detected_confidence: Option<f32> = None;
        while self.pending_audio.len() >= WAKE_WORD_WINDOW_SIZE {
            let chunk: Vec<f32> = self.pending_audio.drain(..WAKE_WORD_WINDOW_SIZE).collect();
            if let Some(score) = self.process_step(&chunk)?
                && score >= self.threshold
            {
                detected_confidence = Some(score);
                // Reset feature windows to prevent immediate double-triggering on the same utterance
                self.reset();
                break;
            }
        }

        if let Some(confidence) = detected_confidence {
            Ok(WakeWordStatus::Detected { confidence })
        } else {
            Ok(WakeWordStatus::NotDetected)
        }
    }

    fn reset(&mut self) {
        self.pending_audio.clear();
        self.mel_context.fill(0.0);
        self.mel_buffer.clear();
        self.mel_frames_since_embed = 0;
        self.embedding_buffer.clear();
        self.last_score = 0.0;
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
