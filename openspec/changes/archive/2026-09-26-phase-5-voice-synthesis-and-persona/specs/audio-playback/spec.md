# Capability Specification: audio-playback

## 1. Overview
The `audio-playback` capability streams synthesized PCM audio to the host audio output (PipeWire/ALSA) via `cpal`. It manages playback state, emits `Event::PlaybackComplete` to transition `DaemonFsm` from `Speaking` to `Idle` upon finishing, and provides instant audio cancellation for voice barge-in: when `Event::WakeWordDetected` occurs during playback, the audio stream immediately aborts and `DaemonFsm` transitions directly to `Listening`. Trait abstractions allow deterministic unit testing under Strict TDD without physical audio hardware.

## 2. Requirements

### REQ-PB-001: Asynchronous Audio Output Streaming
The playback engine MUST stream PCM audio buffers to the system default audio output device using `cpal` (targeting PipeWire). Playback SHALL run asynchronously without blocking the daemon event loop.

### REQ-PB-002: Playback Completion Notification
Upon reaching the end of the audio buffer without interruption, the playback engine MUST emit `Event::PlaybackComplete` to `DaemonFsm`, transitioning the state machine from `Speaking` to `Idle`.

### REQ-PB-003: Instant Barge-In Interruption
The playback engine MUST support immediate playback cancellation via a cancellation token or abort handle. When `Event::WakeWordDetected` is dispatched while in `State::Speaking`:
- The playback engine MUST immediately halt the output stream (<20 ms latency).
- The output buffer SHALL be drained or discarded immediately.
- `DaemonFsm` MUST transition from `Speaking` to `Listening`.

### REQ-PB-004: Device Unavailable Error Handling
If the default audio output device cannot be initialized or the stream encounters an underflow/fatal error, the engine MUST return `Err(PlaybackError::DeviceUnavailable)` without panicking.

### REQ-PB-005: Mock Audio Sink for Strict TDD
The module SHALL define an `AudioSink` trait and implement `MockAudioSink`. `MockAudioSink` MUST record submitted audio buffers, track playback state, and simulate immediate cancellation on request without requiring system audio devices.

## 3. Scenarios

### Scenario: Successful Audio Playback Completion (Happy Path)
- **Given** an `AudioSink` and a synthesized PCM audio buffer of 2 seconds duration
- **And** the daemon is in `Speaking` state
- **When** playback is initiated and allowed to stream to completion
- **Then** the audio buffer MUST be consumed in full
- **And** `Event::PlaybackComplete` MUST be emitted to `DaemonFsm`
- **And** the state machine MUST transition from `Speaking` to `Idle`

### Scenario: Instant Barge-In Interruption During Speaking (Happy Path)
- **Given** active audio playback streaming in `Speaking` state
- **When** the user utters the wake word and `Event::WakeWordDetected` is dispatched
- **Then** the playback cancellation token MUST be triggered immediately
- **And** audio output streaming MUST halt within 20 milliseconds
- **And** `DaemonFsm` MUST transition from `Speaking` to `Listening`

### Scenario: Audio Output Device Unavailable (Error Path)
- **Given** no valid audio output device detected on the system
- **When** playback is attempted
- **Then** the engine MUST return `Err(PlaybackError::DeviceUnavailable)`
- **And** `DaemonFsm` MUST transition to `Idle`

### Scenario: Empty Audio Buffer Playback (Edge Case)
- **Given** an audio buffer containing 0 samples
- **When** `play()` is invoked
- **Then** the engine MUST immediately return `Ok(PlaybackStatus::Completed)` without blocking
- **And** no hardware stream allocation SHALL occur
