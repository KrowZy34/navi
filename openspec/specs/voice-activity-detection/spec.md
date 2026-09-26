# Capability Specification: voice-activity-detection

## 1. Overview
The `voice-activity-detection` capability detects speech presence and speech boundaries during the daemon's `Listening` state. It executes stateful Silero VAD ONNX models over 512-sample (~32 ms) 16,000 Hz mono PCM chunks. It tracks continuous silence duration (configurable: 600–800 ms) following active speech, triggers `Event::SpeechEnd` to close user speech capture, and delivers the accumulated speech buffer for downstream transcription. A mock provider allows deterministic unit testing under Strict TDD.

## 2. Requirements

### REQ-VAD-001: Stateful Chunk Inference
The VAD engine MUST process 16,000 Hz mono `f32` PCM audio in fixed chunks of 512 samples (~32 ms). The engine MUST maintain and update internal recurrent state tensors (`h` and `c`) across successive inferences within a session.

### REQ-VAD-002: Speech Probability Scoring
For each 512-sample chunk, the VAD engine MUST output a speech probability score between 0.0 and 1.0. A chunk SHALL be classified as speech when the probability meets or exceeds a configurable speech threshold (default: 0.50), and silence otherwise.

### REQ-VAD-003: Speech Audio Buffer Accumulation
While in `Listening` state, the VAD subsystem MUST accumulate incoming 16kHz audio samples into a continuous speech buffer.

### REQ-VAD-004: Silence Boundary Tracking and Timeout
Following active speech detection, the VAD engine MUST track the cumulative duration of consecutive silence chunks. When continuous silence reaches or exceeds a configured silence threshold (default: 700 ms, within the 600–800 ms range):
- The VAD engine MUST determine that speech has ended.
- The pipeline MUST dispatch `Event::SpeechEnd` to `DaemonFsm`.

### REQ-VAD-005: Speech Buffer Flush
Upon detecting `SpeechEnd`, the VAD subsystem MUST flush the accumulated speech buffer, returning the captured audio slice and resetting buffer accumulation for subsequent interactions.

### REQ-VAD-006: Session State Reset
The VAD engine MUST provide a `reset()` method that reinitializes recurrent hidden states (`h` and `c`) to zeros and resets silence duration counters.

### REQ-VAD-007: Mock VAD Provider for Strict TDD
The module SHALL define a `VadDetector` trait and implement `MockVadDetector`. `MockVadDetector` MUST allow programmatic control over speech probabilities and silence triggers to ensure deterministic unit testing without requiring binary ONNX models.

## 3. Scenarios

### Scenario: Speech Ingestion and Silence Timeout Trigger (Happy Path)
- **Given** a `VadDetector` initialized with speech threshold 0.50 and silence timeout 700 ms
- **And** the daemon is in `Listening` state
- **When** speech chunks with probability >= 0.80 are ingested for 1,500 ms
- **And** subsequent silence chunks with probability <= 0.15 are ingested for 700 ms (22 consecutive 512-sample chunks)
- **Then** the detector MUST signal speech completion
- **And** `Event::SpeechEnd` MUST be dispatched to `DaemonFsm`
- **And** the accumulated speech buffer MUST be flushed and made available to downstream consumers

### Scenario: Transient Silence Within Utterance (Happy Path)
- **Given** a user is actively speaking in `Listening` state
- **When** a brief pause of 300 ms (silence below 700 ms threshold) occurs between spoken words
- **And** speech resumes with probability >= 0.50
- **Then** the silence timer MUST reset to zero
- **And** the FSM MUST remain in `Listening` state without emitting `SpeechEnd`

### Scenario: Low Probability Ambient Noise Ignored (Rejection Path)
- **Given** the daemon is in `Listening` state
- **When** ambient noise chunks with speech probability 0.25 (below 0.50 threshold) are ingested
- **Then** the chunks SHALL NOT be classified as speech
- **And** the detector SHALL NOT initiate an active speech session

### Scenario: VAD Model Loading Failure (Error Path)
- **Given** an invalid or missing Silero VAD ONNX model file path
- **When** `OnnxVadDetector::new()` is initialized
- **Then** initialization MUST fail and return `VadError::ModelLoadFailed`

### Scenario: Recurrent State Reset (Edge Case)
- **Given** a VAD session with mutated recurrent states `h` and `c`
- **When** `reset()` is invoked on the detector
- **Then** hidden states `h` and `c` MUST be zero-initialized
- **And** cumulative silence counters MUST be reset to zero
