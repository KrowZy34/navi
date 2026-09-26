# Capability Specification: voice-synthesis

## 1. Overview
The `voice-synthesis` capability converts response text into natural Spanish speech matching Kasane Teto's vocal timbre. It employs a two-stage hybrid synthesis pipeline: base neutral Spanish phoneme generation via Piper TTS, followed by timbre conversion using a Retrieval-based Voice Conversion (RVC) model trained on Kasane Teto VCV voicebank samples. It provides graceful fallback to base TTS upon RVC timeouts or errors, and validates input text. Trait abstractions enable deterministic testing under Strict TDD without external models or GPU resources.

## 2. Requirements

### REQ-VS-001: Base Spanish Text-to-Speech Synthesis
The synthesis engine MUST generate 16-bit or 32-bit floating point PCM audio from Spanish text using Piper TTS (`TtsEngine`).

### REQ-VS-002: RVC Vocal Timbre Conversion
The engine MUST pass the generated base TTS audio through an RVC model (`VoiceConverter`) configured with Kasane Teto's vocal profile to transform pitch, formants, and timbre into Kasane Teto's signature voice.

### REQ-VS-003: Graceful RVC Fallback
If the RVC conversion times out, crashes, or returns an error, the synthesis engine MUST fall back to returning the base Piper TTS audio output without failing the synthesis pipeline.

### REQ-VS-004: Empty and Invalid Text Rejection
If the input text is empty, contains only whitespace, or exceeds maximum allowable length, the engine MUST reject the input and return `Err(SynthesisError::EmptyText)` without invoking TTS or RVC models.

### REQ-VS-005: Trait Abstractions and Strict TDD Mocks
The module SHALL define `TtsEngine`, `VoiceConverter`, and `VoiceSynthesisEngine` traits, and provide `MockTtsEngine` and `MockVoiceConverter` implementations. The mock implementations MUST support simulated audio generation, simulated conversion latency, and configurable failure injection.

## 3. Scenarios

### Scenario: Full Hybrid Voice Synthesis (Happy Path)
- **Given** a `VoiceSynthesisEngine` configured with `MockTtsEngine` and `MockVoiceConverter`
- **When** the Spanish response text "¡Hola, soy Teto!" is submitted for synthesis
- **Then** `MockTtsEngine` MUST produce base speech PCM audio
- **And** `MockVoiceConverter` MUST transform the audio into Kasane Teto timbre
- **And** the engine MUST return the timbre-converted audio buffer

### Scenario: Graceful Fallback on RVC Failure (Edge Case)
- **Given** a `MockVoiceConverter` configured to return `Err(SynthesisError::ConversionFailed)`
- **When** the response text "Comando ejecutado con éxito" is submitted
- **Then** the engine MUST log the RVC conversion failure
- **And** the engine MUST return the base Piper TTS audio without throwing an error

### Scenario: Empty Text Rejection (Error Path)
- **Given** an empty or whitespace-only text string `   `
- **When** `synthesize()` is invoked
- **Then** the engine MUST return `Err(SynthesisError::EmptyText)`
- **And** neither TTS nor RVC engines SHALL be invoked

### Scenario: Base TTS Failure (Error Path)
- **Given** a `MockTtsEngine` configured to return `Err(SynthesisError::GenerationFailed)`
- **When** text is submitted for synthesis
- **Then** the engine MUST return `Err(SynthesisError::GenerationFailed)`
- **And** RVC conversion SHALL NOT be attempted
