use std::sync::Arc;
use teto_assistant::audio::buffer::AudioRingBuffer;
use teto_assistant::audio::source::{AudioSource, CpalAudioSource};
use teto_assistant::detector::accumulator::SpeechAccumulator;
use teto_assistant::detector::traits::{VadDetector, VadStatus, WakeWordDetector, WakeWordStatus};
use teto_assistant::detector::vad::{MockVadDetector, VAD_CHUNK_SIZE};
use teto_assistant::detector::wakeword::MockWakeWordDetector;
use teto_assistant::fsm::engine::DaemonFsm;
use teto_assistant::fsm::state::{Event, State};
use tokio::sync::Mutex;
use tracing::{info, warn};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    info!("Starting Kasane Teto Voice Assistant Daemon (KTV-Daemon)...");

    // Initialize deterministic state machine
    let (fsm, mut state_rx) = DaemonFsm::new(32);
    let initial_state = fsm.state();
    let fsm = Arc::new(Mutex::new(fsm));
    info!("FSM initialized in state: {:?}", initial_state);

    // Spawn state change observer
    tokio::spawn(async move {
        while let Ok(state) = state_rx.recv().await {
            info!("State transition broadcast: {:?}", state);
        }
    });

    // Initialize 1-second circular audio buffer (16,000 samples @ 16 kHz)
    let buffer = AudioRingBuffer::new(16_000);
    let mut rx = buffer.rx;

    // Initialize CPAL audio source from default device
    let mut source = CpalAudioSource::new(None);
    match source.start(buffer.tx) {
        Ok(()) => info!("Audio capture pipeline started successfully"),
        Err(err) => warn!(
            "Could not start audio capture device (headless mode active): {}",
            err
        ),
    }

    // Ingestion worker consuming resampled audio from ring buffer
    let fsm_ingest = Arc::clone(&fsm);
    let ingestion_worker = tokio::spawn(async move {
        let mut sample_batch = [0.0f32; 160];
        let mut vad_chunk_buffer = Vec::with_capacity(VAD_CHUNK_SIZE);
        let mut ww_detector = MockWakeWordDetector::new(0.60);
        let mut vad_detector = MockVadDetector::new(0.50, 700);
        let mut accumulator = SpeechAccumulator::default();

        loop {
            let read = AudioRingBuffer::read_samples(&mut rx, &mut sample_batch);
            if read > 0 {
                let current_state = {
                    let locked = fsm_ingest.lock().await;
                    locked.state()
                };

                match current_state {
                    State::Idle | State::Speaking => {
                        // Wake word evaluation (and barge-in interruption during Speaking)
                        if let Ok(WakeWordStatus::Detected { confidence }) =
                            ww_detector.process_frame(&sample_batch[..read])
                        {
                            info!(
                                "Wake word 'Oye Teto' detected (confidence: {:.2})",
                                confidence
                            );
                            let mut locked = fsm_ingest.lock().await;
                            let _ = locked.dispatch(Event::WakeWordDetected);
                            accumulator.clear();
                            vad_chunk_buffer.clear();
                            vad_detector.reset();
                        }
                    }
                    State::Listening => {
                        // Accumulate samples for 512-sample VAD chunk evaluation
                        vad_chunk_buffer.extend_from_slice(&sample_batch[..read]);
                        accumulator.push_samples(&sample_batch[..read]);

                        while vad_chunk_buffer.len() >= VAD_CHUNK_SIZE {
                            let mut chunk = [0.0f32; VAD_CHUNK_SIZE];
                            chunk.copy_from_slice(&vad_chunk_buffer[..VAD_CHUNK_SIZE]);
                            vad_chunk_buffer.drain(..VAD_CHUNK_SIZE);

                            match vad_detector.process_chunk(&chunk) {
                                Ok(VadStatus::Silence {
                                    speech_ended: true, ..
                                }) => {
                                    info!(
                                        "Speech boundary detected (cutoff @ 700ms silence). Flushing speech buffer ({} samples).",
                                        accumulator.len()
                                    );
                                    let _speech_samples = accumulator.flush();
                                    let mut locked = fsm_ingest.lock().await;
                                    let _ = locked.dispatch(Event::SpeechEnd);
                                    break;
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    warn!("VAD processing error: {}", err);
                                }
                            }
                        }
                    }
                    _ => {
                        // Other states: discard or idle
                    }
                }
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(10)).await;
        }
    });

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("Shutdown signal received. Terminating KTV-Daemon...");
        }
    }

    let _ = source.stop();
    ingestion_worker.abort();
    info!("KTV-Daemon shut down cleanly.");
    Ok(())
}
