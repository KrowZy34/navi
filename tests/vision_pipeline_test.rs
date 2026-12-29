use navi::cognitive::error::CognitiveError;
use navi::cognitive::vision::{
    DEFAULT_VIDEO_FRAME_MAX_DIM, DEFAULT_VISION_NUM_CTX, MockVisionClient, TempWorkDir,
    encode_base64, prepare_image_for_vision,
};
use navi::desktop::models::NiriWindow;
use navi::desktop::niri::{MINIMAL_VALID_PNG_1X1, MockNiriClient};
use navi::tools::policy::{PolicyEngine, PolicyLevel};
use navi::tools::registry::LiveToolRegistry;
use navi::tools::traits::{ToolRegistry, ToolSecurity};
use navi::tools::vision::VisionToolHandler;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn test_inspect_window_visual_captures_analyzes_evicts_vram_and_deletes_temp_png() {
    let niri = Arc::new(MockNiriClient::with_windows(vec![
        NiriWindow {
            id: 10,
            title: Some("Documentos — Dolphin".to_string()),
            app_id: Some("org.kde.dolphin".to_string()),
            pid: Some(2001),
            workspace_id: Some(1),
            is_focused: false,
        },
        NiriWindow {
            id: 11,
            title: Some("Navi — Firefox".to_string()),
            app_id: Some("firefox".to_string()),
            pid: Some(2002),
            workspace_id: Some(1),
            is_focused: true,
        },
    ]));
    let vision = Arc::new(MockVisionClient::with_response(
        "Se ven 3 carpetas en Dolphin: Proyectos, Descargas y Documentos.",
    ));
    let handler = Arc::new(VisionToolHandler::new(
        Arc::clone(&niri),
        Arc::clone(&vision),
    ));

    let policy = PolicyEngine::default();
    assert_eq!(
        policy
            .evaluate(
                "inspect_window_visual",
                r#"{"question":"qué carpetas hay?"}"#
            )
            .level,
        PolicyLevel::Level0ReadOnly
    );

    let mut reg = LiveToolRegistry::new().with_policy(policy);
    reg.register_vision_tools(handler);
    assert_eq!(
        reg.classify("inspect_window_visual", r#"{"question":"qué hay?"}"#),
        ToolSecurity::Safe
    );

    // 1. Target Dolphin by `window_query`
    let reply = reg
        .execute(
            "inspect_window_visual",
            r#"{"question":"qué carpetas hay?","window_query":"dolphin"}"#,
        )
        .await
        .unwrap();
    assert!(reply.contains("Dolphin"));

    // Verify Niri captured exact window ID 10 and temp PNG was DELETED immediately!
    let shots = niri.captured_screenshots();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].0, Some(10));
    assert!(
        !shots[0].1.exists(),
        "Temporary screenshot '{}' MUST be deleted after inference",
        shots[0].1.display()
    );
    assert!(
        !shots[0].1.parent().unwrap().exists(),
        "Temporary work directory MUST be deleted on drop"
    );

    // Verify base64 PNG matched exact captured bytes and VRAM unload was invoked!
    let calls = vision.seen_calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].0.contains("org.kde.dolphin"));
    assert_eq!(calls[0].1.len(), 1);
    assert_eq!(calls[0].1[0], encode_base64(MINIMAL_VALID_PNG_1X1));
    assert_eq!(vision.unload_count(), 1);

    // Verify invalid explicit `window_id` (`-1`, string) fails closed WITHOUT capturing focused window
    assert!(
        reg.execute(
            "inspect_window_visual",
            r#"{"question":"qué hay?","window_id":-1}"#,
        )
        .await
        .is_err()
    );
    assert!(
        reg.execute(
            "inspect_window_visual",
            r#"{"question":"qué hay?","window_id":"invalid"}"#,
        )
        .await
        .is_err()
    );
    assert_eq!(niri.captured_screenshots().len(), 1);
}

#[tokio::test]
async fn test_inspect_window_visual_unloads_vram_and_deletes_temp_when_cancelled_mid_flight() {
    let niri = Arc::new(MockNiriClient::with_windows(vec![NiriWindow {
        id: 77,
        title: Some("Browser".to_string()),
        app_id: Some("firefox".to_string()),
        pid: Some(4000),
        workspace_id: Some(1),
        is_focused: true,
    }]));
    let vision =
        Arc::new(MockVisionClient::with_response("Slow reply").with_delay(Duration::from_secs(5)));
    let handler = Arc::new(VisionToolHandler::new(
        Arc::clone(&niri),
        Arc::clone(&vision),
    ));

    // Cancel future mid-inference (simulating voice barge-in)
    let cancelled = tokio::time::timeout(
        Duration::from_millis(50),
        handler.inspect_window_visual(r#"{"question":"qué dice?"}"#),
    )
    .await;
    assert!(cancelled.is_err());

    // Give detached Drop-spawned unload task a brief slice to execute
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(vision.unload_count(), 1);

    let shots = niri.captured_screenshots();
    assert_eq!(shots.len(), 1);
    assert!(!shots[0].1.exists());
}

#[tokio::test]
async fn test_inspect_window_visual_cleans_up_temp_files_and_evicts_vram_even_on_error() {
    let niri = Arc::new(MockNiriClient::with_windows(vec![NiriWindow {
        id: 42,
        title: Some("Settings".to_string()),
        app_id: Some("org.gnome.Settings".to_string()),
        pid: Some(3000),
        workspace_id: Some(1),
        is_focused: true,
    }]));
    let vision = Arc::new(MockVisionClient::with_error(
        CognitiveError::ServiceUnavailable("ollama vision model not pulled".to_string()),
    ));
    let handler = VisionToolHandler::new(Arc::clone(&niri), Arc::clone(&vision));

    let err = handler
        .inspect_window_visual(r#"{"question":"qué dice?"}"#)
        .await
        .unwrap_err();
    assert!(err.contains("Vision model inference failed"));

    // Screenshot MUST still be deleted and VRAM unload MUST still have been attempted!
    let shots = niri.captured_screenshots();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].0, Some(42));
    assert!(!shots[0].1.exists());
    assert_eq!(vision.unload_count(), 1);
}

#[tokio::test]
async fn test_ffmpeg_downscales_oversized_png_and_extracts_local_video_keyframes_if_installed() {
    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let has_ffprobe = std::process::Command::new("ffprobe")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_ffmpeg || !has_ffprobe {
        return; // ffmpeg/ffprobe not installed in minimal runner
    }

    // 4 square frames at DEFAULT_VIDEO_FRAME_MAX_DIM (512 px) stay well inside 2048-token context
    const {
        assert!(DEFAULT_VIDEO_FRAME_MAX_DIM <= 512);
        assert!(DEFAULT_VISION_NUM_CTX >= 2048);
    }

    let tmp_dir = TempWorkDir::new("ffmpeg_e2e").unwrap();

    // 1. Generate a real 2400x1350 PNG and verify downscaling triggers and shrinks cleanly
    let big_png = tmp_dir.path().join("big_4k_window.png");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=2400x1350:rate=1",
            "-frames:v",
            "1",
            &big_png.to_string_lossy(),
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let resized_bytes = prepare_image_for_vision(&big_png, tmp_dir.path(), 1024, "ffmpeg")
        .await
        .unwrap();
    assert!(!resized_bytes.is_empty());
    // Output should be JPEG (SOI 0xFF 0xD8) downscaled from 2400x1350 to 1024x576 (5.5x fewer VLM patches)
    assert_eq!(&resized_bytes[..2], &[0xFF, 0xD8]);
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
            &tmp_dir.path().join("resized.jpg").to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(probe.status.success());
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "1024x576");

    // 1b. If ffmpeg fails on an oversized PNG (> max_dim), prepare_image_for_vision MUST error
    //     rather than bypassing the dimension ceiling!
    let resize_err =
        prepare_image_for_vision(&big_png, tmp_dir.path(), 1024, "nonexistent-ffmpeg-bin")
            .await
            .unwrap_err();
    assert!(resize_err.contains("exceed max_dim"));

    // 2. Generate a real 2-second video whose filename contains a colon (like OBS/Niri recordings!)
    let clip_path = tmp_dir.path().join("recording_12:30.mp4");
    let clip_out = format!("file:{}", clip_path.to_string_lossy());
    let vid_status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=10:duration=2",
            &clip_out,
        ])
        .status()
        .unwrap();
    assert!(vid_status.success());

    let niri = Arc::new(MockNiriClient::new());
    let vision = Arc::new(MockVisionClient::with_response(
        "El clip muestra un patrón de prueba de colores.",
    ));
    let handler = Arc::new(VisionToolHandler::new(niri, Arc::clone(&vision)));

    let mut reg = LiveToolRegistry::new().with_policy(PolicyEngine::default());
    reg.register_vision_tools(handler);

    let video_args = serde_json::json!({
        "path": clip_path.to_string_lossy(),
        "question": "qué se ve en el video?",
        "max_frames": 3
    })
    .to_string();
    let reply = reg
        .execute("analyze_local_video", &video_args)
        .await
        .unwrap();
    assert!(reply.contains("patrón de prueba"));

    let calls = vision.seen_calls();
    assert_eq!(calls.len(), 1);
    assert!((1..=3).contains(&calls[0].1.len()));
    assert_eq!(vision.unload_count(), 1);

    // 2b. Sub-0.5s short clip (0.3 s) MUST still extract at least 1 frame via `eof_action=pass`!
    let short_clip = tmp_dir.path().join("short_03s.mp4");
    let short_status = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=30:duration=0.3",
            &short_clip.to_string_lossy(),
        ])
        .status()
        .unwrap();
    assert!(short_status.success());

    let short_args = serde_json::json!({
        "path": short_clip.to_string_lossy(),
        "question": "qué se ve en el clip corto?",
        "max_frames": 3
    })
    .to_string();
    let short_reply = reg
        .execute("analyze_local_video", &short_args)
        .await
        .unwrap();
    assert!(!short_reply.is_empty());
    let calls_after_short = vision.seen_calls();
    assert_eq!(calls_after_short.len(), 2);
    assert!(!calls_after_short[1].1.is_empty());
    assert_eq!(vision.unload_count(), 2);

    // 3. SSRF / flag / virtual-device paths must fail closed
    assert!(
        reg.execute(
            "analyze_local_video",
            r#"{"path":"https://evil.example/video.mp4","question":"qué es?"}"#
        )
        .await
        .is_err()
    );
    assert!(
        reg.execute(
            "analyze_local_video",
            r#"{"path":"/dev/zero","question":"qué es?"}"#
        )
        .await
        .is_err()
    );
}
