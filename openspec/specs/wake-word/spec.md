# Capability Specification: wake-word

## 1. Overview
The `wake-word` capability continuously analyzes 16,000 Hz mono PCM audio frames during daemon `Idle` and `Speaking` states to identify the trigger phrase "Oye Teto". It leverages ONNX Runtime (`ort`) running an openWakeWord acoustic model with sliding window inference. When inference confidence meets or exceeds a configured threshold, it emits a trigger event to the daemon state machine (`DaemonFsm`). A mock detector enables deterministic unit testing under Strict TDD without ONNX runtime dependencies.

## 2. Requirements

### REQ-WW-001: Audio Window Ingestion
The wake word detector MUST accept single-channel 16,000 Hz `f32` PCM audio samples. The detector SHALL maintain an internal sliding audio window of 1,280 samples (80 ms) for incremental feature extraction and scoring.

### REQ-WW-002: Model Loading and Session Initialization
The detector MUST load the openWakeWord ONNX model from a specified file path using `ort`. If the model path does not exist, contains corrupted ONNX bytecode, or fails session initialization, initialization MUST fail and return `WakeWordError::ModelLoadFailed`.

### REQ-WW-003: Confidence Threshold Evaluation
The detector MUST evaluate the predicted probability for the target wake phrase ("Oye Teto") against a configurable threshold (default: 0.60).
- If probability >= threshold, the detector MUST return `WakeWordStatus::Detected { confidence }`.
- If probability < threshold, the detector MUST return `WakeWordStatus::NotDetected`.

### REQ-WW-004: Event Generation & FSM Integration
Upon positive wake word detection, the audio engine SHALL generate and dispatch `Event::WakeWordDetected` to `DaemonFsm`.

### REQ-WW-005: State and Window Reset
The detector MUST provide a `reset()` method that clears the sliding window buffer and internal inference state upon state transitions or following positive detection.

### REQ-WW-006: Mock Wake Word Detector for Strict TDD
The module SHALL define a `WakeWordDetector` trait and provide a `MockWakeWordDetector` implementation. `MockWakeWordDetector` MUST allow pre-programming detection triggers or custom probability sequences to facilitate fully deterministic tests without ONNX binaries.

## 3. Scenarios

### Scenario: Wake Word Detected with High Confidence (Happy Path)
- **Given** a `WakeWordDetector` configured with a confidence threshold of 0.60
- **When** a 1,280-sample 16kHz audio frame corresponding to the wake phrase is processed
- **Then** the detector MUST return `WakeWordStatus::Detected` with confidence >= 0.60
- **And** the pipeline MUST dispatch `Event::WakeWordDetected` to `DaemonFsm`

### Scenario: Audio Frame Below Detection Threshold (Rejection Path)
- **Given** a `WakeWordDetector` configured with a confidence threshold of 0.60
- **When** an ambient noise or non-trigger speech audio frame is processed producing a confidence of 0.35
- **Then** the detector MUST return `WakeWordStatus::NotDetected`
- **And** no state transition event SHALL be dispatched

### Scenario: Barge-In Wake Word During Speaking State (Happy Path)
- **Given** the daemon is in `Speaking` state
- **And** the wake word detector is active on the incoming microphone stream
- **When** the wake phrase is detected with confidence >= 0.60
- **Then** `Event::WakeWordDetected` MUST be dispatched
- **And** the state machine MUST transition from `Speaking` to `Listening`

### Scenario: Model Initialization Failure (Error Path)
- **Given** an invalid or non-existent ONNX model file path
- **When** `OnnxWakeWordDetector::new()` is invoked
- **Then** initialization MUST fail and return `WakeWordError::ModelLoadFailed`

### Scenario: Window Reset on State Transition (Edge Case)
- **Given** a detector with partially accumulated audio samples in its sliding buffer
- **When** `reset()` is invoked
- **Then** all accumulated samples and internal model state MUST be cleared
- **And** subsequent scoring MUST start from an empty window
