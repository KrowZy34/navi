# Capability Specification: audio-capture

## 1. Overview
The `audio-capture` capability provides low-latency, real-time audio ingestion from system audio devices (PipeWire/ALSA) into the daemon. It abstracts audio stream acquisition via `cpal`, dynamically resamples incoming PCM streams to 16,000 Hz mono `f32` via `rubato`, and transfers audio frames via a lock-free circular ring buffer to async downstream consumers. A trait-based mock audio source enables strict TDD without physical hardware.

## 2. Requirements

### REQ-AC-001: Device Stream Acquisition
The audio capture engine MUST capture audio from the default system capture device using `cpal`. If the default device is unavailable or fails to open, the capture engine MUST return `AudioCaptureError::DeviceUnavailable`.

### REQ-AC-002: Format Normalization & Resampling
The audio engine MUST convert incoming audio of varying sample rates (including 44.1 kHz and 48 kHz) and channel counts (mono and stereo) to 16,000 Hz single-channel (mono) 32-bit floating point PCM (`f32`) using `rubato`.

### REQ-AC-003: Unsupported Audio Format Handling
If the input device configuration reports unsupported channel counts, unsupported sample formats, or unsupported sample rates, stream initialization MUST fail and return `AudioCaptureError::UnsupportedFormat`.

### REQ-AC-004: Non-Blocking Lock-Free Transfer
The audio capture callback MUST transfer resampled audio frames to downstream consumers using a lock-free circular ring buffer (`ringbuf`). The audio callback SHALL NOT perform heap allocations, system calls, or lock acquisition that could cause thread blocking or priority inversion.

### REQ-AC-005: Ring Buffer Overrun Protection
When the ring buffer is full because downstream consumption is delayed, the capture engine MUST discard new incoming frames without blocking the callback and SHALL increment an overrun metric.

### REQ-AC-006: Mock Audio Source for Deterministic Testing
The module SHALL define an `AudioSource` trait and a `MockAudioSource` implementation. `MockAudioSource` MUST allow injecting synthetic PCM buffers to verify resampling, channel downmixing, and ring buffer transmission in automated unit tests.

## 3. Scenarios

### Scenario: Capture and Resample 48kHz Stereo Stream (Happy Path)
- **Given** a `MockAudioSource` configured for 48,000 Hz, 2 channels (stereo), producing a 440 Hz sine wave
- **When** the audio capture pipeline ingests 480 stereo frames (10 ms)
- **Then** the resampler downmixes the channels to mono
- **And** the ring buffer receives exactly 160 mono `f32` samples at 16,000 Hz within tolerance

### Scenario: Capture and Resample 44.1kHz Mono Stream (Happy Path)
- **Given** an audio source configured at 44,100 Hz mono
- **When** the pipeline processes 441 samples
- **Then** the resampler produces 160 mono `f32` samples at 16,000 Hz

### Scenario: Device Unavailable on Initialization (Error Path)
- **Given** no audio capture device is detected on the host system
- **When** the audio capture engine attempts to build and start the input stream
- **Then** initialization MUST terminate immediately with `AudioCaptureError::DeviceUnavailable`

### Scenario: Incompatible Stream Configuration (Error Path)
- **Given** an audio input device requesting 0 channels or an unsupported sample format
- **When** the capture engine initializes stream parameters
- **Then** the pipeline MUST return `AudioCaptureError::UnsupportedFormat`

### Scenario: Ring Buffer Capacity Overrun (Edge Case)
- **Given** an active capture pipeline with a ring buffer filled to maximum capacity
- **And** downstream consumer processing is paused
- **When** the audio callback receives subsequent audio frames
- **Then** the callback MUST return immediately without blocking
- **And** the dropped frame count SHALL increment without memory leaks or panics
