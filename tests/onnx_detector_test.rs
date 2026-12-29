use navi::audio::source::recommended_chunk_size;
use navi::detector::error::WakeWordError;
use navi::detector::traits::{VadDetector, VadStatus, WakeWordDetector, WakeWordStatus};
use navi::detector::vad::{SileroVadDetector, VAD_CHUNK_SIZE};
use navi::detector::wakeword::OpenWakeWordDetector;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn local_models_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let dir = PathBuf::from(home).join(".local/share/navi/models");
    dir.exists().then_some(dir)
}

#[test]
fn test_recommended_chunk_size_for_common_rates() {
    assert_eq!(recommended_chunk_size(48_000), 480);
    assert_eq!(recommended_chunk_size(44_100), 441);
    assert_eq!(recommended_chunk_size(16_000), 160);
    assert_eq!(recommended_chunk_size(8_000), 80);
}

#[test]
fn test_openwakeword_from_models_reports_missing_files() {
    let err = OpenWakeWordDetector::from_models(
        "missing_mel.onnx",
        "missing_emb.onnx",
        "missing_cls.onnx",
        0.60,
    )
    .unwrap_err();
    assert!(matches!(err, WakeWordError::ModelLoadFailed(_)));
}

#[test]
fn test_real_silero_vad_v5_silence_and_real_speech_boundary() {
    let Some(models_dir) = local_models_dir() else {
        return; // Models not installed in CI runner
    };
    let vad_path = models_dir.join("silero_vad.onnx");
    if !vad_path.exists() {
        return;
    }

    let mut vad =
        SileroVadDetector::new(&vad_path, 0.50, 400).expect("Silero VAD v5 ONNX must load cleanly");

    // 1. Feed 1 second of pure silence (32 chunks * 512 samples) -> must stay Silence without speech_ended
    let silence_chunk = [0.0f32; VAD_CHUNK_SIZE];
    for _ in 0..32 {
        let status = vad
            .process_chunk(&silence_chunk)
            .expect("Silero VAD inference must succeed on silence");
        assert!(
            matches!(
                status,
                VadStatus::Silence {
                    speech_ended: false,
                    ..
                }
            ),
            "Pure silence must not trigger speech or premature end, got {status:?}"
        );
    }

    // 2. If Piper Spanish voice is available locally, synthesize real Spanish speech and verify VAD detects speech + silence cutoff
    let piper_bin = PathBuf::from(std::env::var("HOME").unwrap()).join(".local/opt/piper/piper");
    let voice_path = models_dir.join("es_MX-claude-high.onnx");
    if !piper_bin.exists() || !voice_path.exists() {
        return;
    }

    vad.reset();

    let mut child = Command::new(&piper_bin)
        .args(["--model", voice_path.to_str().unwrap(), "--output-raw"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to spawn piper for VAD test");

    {
        use std::io::Write;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"Hola Navi, revisa las ventanas abiertas.")
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());

    // Downsample Piper's 22050 Hz i16 PCM to 16000 Hz f32 via linear interpolation for VAD check
    let pcm22: Vec<f32> = output
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c) as f32 / 32768.0)
        .collect();
    let ratio = 22050.0f64 / 16000.0f64;
    let len16 = (pcm22.len() as f64 / ratio) as usize;
    let mut pcm16 = Vec::with_capacity(len16 + 16_000);
    for i in 0..len16 {
        let idx = ((i as f64) * ratio) as usize;
        pcm16.push(pcm22[idx.min(pcm22.len() - 1)]);
    }
    // Append 1 second of trailing silence to trigger speech_ended
    pcm16.resize(pcm16.len() + 16_000, 0.0);

    let mut saw_speech = false;
    let mut saw_speech_ended = false;
    for chunk in pcm16.as_chunks::<VAD_CHUNK_SIZE>().0 {
        match vad.process_chunk(chunk).unwrap() {
            VadStatus::Speech { probability } => {
                assert!(probability >= 0.50);
                saw_speech = true;
            }
            VadStatus::Silence {
                speech_ended: true, ..
            } => {
                saw_speech_ended = true;
                break;
            }
            VadStatus::Silence { .. } => {}
        }
    }

    assert!(
        saw_speech,
        "Silero VAD v5 must detect real Spanish speech audio"
    );
    assert!(
        saw_speech_ended,
        "Silero VAD v5 must emit speech_ended after trailing silence"
    );
}

#[test]
fn test_real_openwakeword_3_stage_onnx_pipeline_on_silence() {
    let Some(models_dir) = local_models_dir() else {
        return; // Models not installed in CI runner
    };
    let ww_dir = models_dir.join("wakeword");
    let mel = ww_dir.join("melspectrogram.onnx");
    let emb = ww_dir.join("embedding_model.onnx");
    let custom_cls = ww_dir.join("oye_navi.onnx");
    let cls = if custom_cls.exists() {
        custom_cls
    } else {
        ww_dir.join("hey_mycroft_v0.1.onnx")
    };
    if !mel.exists() || !emb.exists() || !cls.exists() {
        return;
    }

    let mut detector = OpenWakeWordDetector::from_models(&mel, &emb, &cls, 0.60)
        .expect("openWakeWord 3-stage ONNX pipeline must load cleanly");

    // Feed 3 seconds of silence (48,000 samples @ 16 kHz) in 80 ms steps (1,280 samples)
    // Enough to fill 76 mel frames AND all 16 embeddings so stage 3 classifier actually runs!
    let step = vec![0.0f32; 1280];
    for _ in 0..38 {
        let status = detector
            .process_frame(&step)
            .expect("openWakeWord 3-stage inference must succeed");
        assert_eq!(
            status,
            WakeWordStatus::NotDetected,
            "Silence must never false-trigger wake word"
        );
    }

    assert_eq!(
        detector.embedding_count(),
        16,
        "3 seconds of 16 kHz audio must populate the full 16-embedding classifier window"
    );
    assert!(
        detector.last_score() < 0.10,
        "Expected near-zero classifier score on silence, got {}",
        detector.last_score()
    );
}
