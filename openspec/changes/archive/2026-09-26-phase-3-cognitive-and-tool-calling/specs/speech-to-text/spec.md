# Capability Specification: speech-to-text

## 1. Overview
The `speech-to-text` capability transcribes 16,000 Hz single-channel (mono) `f32` PCM audio buffers into Spanish text. Triggered by `Event::SpeechEnd` from the audio and VAD subsystem, it passes captured speech to a local Whisper speech recognition engine. It filters out empty audio buffers and non-speech silence, dispatching valid transcriptions to the cognitive engine or returning `DaemonFsm` to `Idle` on silence. A mock STT engine enables deterministic unit testing under Strict TDD without Whisper model dependencies.

## 2. Requirements

### REQ-STT-001: Audio Buffer Ingestion
The STT engine MUST accept 16,000 Hz mono `f32` PCM audio slices representing an accumulated speech segment from the audio buffer.

### REQ-STT-002: Spanish Speech Transcription
The engine MUST transcribe incoming speech into Spanish text. The transcription SHALL trim leading and trailing whitespace and normalize punctuation.

### REQ-STT-003: Empty Audio and Silence Rejection
If the input audio buffer is empty, contains fewer than 1,600 samples (100 ms), or contains only silence resulting in an empty transcript:
- The STT engine MUST return `SttResult::NoSpeech` or `Err(SttError::EmptyAudio)`.
- The system SHALL NOT invoke the cognitive engine.
- `DaemonFsm` MUST transition back to `Idle`.

### REQ-STT-004: Engine Failure Handling
If the underlying Whisper engine or local inference service fails, the engine MUST return `Err(SttError::TranscriptionFailed)` without panicking, and the daemon SHALL log the failure and transition to `Idle`.

### REQ-STT-005: Mock STT Engine for Strict TDD
The module SHALL define an `SttEngine` trait and implement `MockSttEngine`. `MockSttEngine` MUST allow configuring canned transcription results or error sequences to verify pipeline behavior deterministically under Strict TDD.

## 3. Scenarios

### Scenario: Transcribe Valid Spanish Speech (Happy Path)
- **Given** an `SttEngine` and a 16kHz audio buffer containing the spoken utterance "Hola Teto"
- **When** `transcribe()` is invoked with the audio buffer
- **Then** the engine MUST return `Ok("Hola Teto")`
- **And** the transcript MUST be forwarded to `CognitiveEngine`

### Scenario: Empty Audio Buffer Rejection (Edge Case)
- **Given** an audio buffer containing 0 samples
- **When** `transcribe()` is invoked
- **Then** the engine MUST return `Err(SttError::EmptyAudio)`
- **And** `DaemonFsm` MUST transition to `Idle`

### Scenario: Silence or Ambient Noise Rejection (Edge Case)
- **Given** an audio buffer containing only low-amplitude ambient noise
- **When** `transcribe()` is invoked
- **Then** the engine MUST return `SttResult::NoSpeech`
- **And** no cognitive event SHALL be dispatched

### Scenario: Engine Inference Failure (Error Path)
- **Given** an `SttEngine` experiencing local service timeout or model execution error
- **When** `transcribe()` is invoked
- **Then** the engine MUST return `Err(SttError::TranscriptionFailed)`
- **And** the system MUST transition to `Idle` and log the error
