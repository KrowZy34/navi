use crate::cognitive::error::CognitiveError;
use crate::cognitive::ollama::OllamaLlmClient;
use reqwest::Client;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_VISION_MAX_DIM: u32 = 1024;
/// 512 px cap keeps 4 square frames at ~1024 Qwen3-VL visual tokens (safely inside `num_ctx = 2048`).
pub const DEFAULT_VIDEO_FRAME_MAX_DIM: u32 = 512;
pub const DEFAULT_VISION_NUM_CTX: u32 = 2048;
pub const MAX_VISION_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const RESIZE_TRIGGER_BYTES: usize = 1_500_000;
pub const MAX_VIDEO_FILE_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_VIDEO_KEYFRAMES: usize = 4;

const VISION_SYSTEM_PROMPT: &str = "\
You are Navi's visual inspection module on Nobara Linux. \
Answer the user's question concisely and factually in Spanish based strictly on what is visible in the provided image(s). \
Do not invent text or UI elements that are not clearly legible.";

static TEMP_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Private (`0700`) RAII temporary directory guaranteed to be deleted on drop (success, error, cancel, or panic).
pub struct TempWorkDir {
    path: PathBuf,
}

impl TempWorkDir {
    pub fn new(prefix: &str) -> Result<Self, String> {
        let pid = std::process::id();
        let seq = TEMP_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        // Prefer user-owned $XDG_RUNTIME_DIR; when falling back to shared /tmp, create the
        // mode-0700 unique leaf directly inside /tmp to avoid pre-created shared parent dirs.
        let dir = if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
        {
            let base = xdg.join("navi-vision");
            std::fs::create_dir_all(&base).map_err(|e| {
                format!(
                    "Failed to create vision temp root '{}': {e}",
                    base.display()
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700));
            }
            base.join(format!("{prefix}-{pid}-{seq}-{nanos}"))
        } else {
            std::env::temp_dir().join(format!("navi-vision-{prefix}-{pid}-{seq}-{nanos}"))
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| {
                    format!("Failed to create vision work dir '{}': {e}", dir.display())
                })?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(&dir).map_err(|e| {
                format!("Failed to create vision work dir '{}': {e}", dir.display())
            })?;
        }

        Ok(Self { path: dir })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Zero-dependency RFC 4648 standard base64 encoder for Ollama `message.images`.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Parses `(width, height)` directly from a PNG `IHDR` header without external image crates.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((width, height))
}

/// Prepares a captured screenshot for 4 GB VRAM inference: downscales via `ffmpeg` when
/// dimensions exceed `max_dim` or byte size exceeds `RESIZE_TRIGGER_BYTES`, with safe fallback.
pub async fn prepare_image_for_vision(
    src_path: &Path,
    work_dir: &Path,
    max_dim: u32,
    ffmpeg_bin: &str,
) -> Result<Vec<u8>, String> {
    let raw = std::fs::read(src_path)
        .map_err(|e| format!("Failed to read screenshot '{}': {e}", src_path.display()))?;
    if raw.is_empty() {
        return Err("Captured screenshot file is empty".to_string());
    }

    let orig_dims = png_dimensions(&raw);
    let exceeds_dim = orig_dims.is_some_and(|(w, h)| w > max_dim || h > max_dim);
    let needs_resize = exceeds_dim || raw.len() > RESIZE_TRIGGER_BYTES;

    if needs_resize {
        let resized_path = work_dir.join("resized.jpg");
        let scale_filter = format!(
            "scale='min({max_dim},iw)':'min({max_dim},ih)':force_original_aspect_ratio=decrease,format=yuvj420p"
        );
        let file_input = format!("file:{}", src_path.to_string_lossy());
        let mut cmd = tokio::process::Command::new(ffmpeg_bin);
        cmd.args([
            "-y",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
            &file_input,
            "-vf",
            &scale_filter,
            "-frames:v",
            "1",
            "-q:v",
            "4",
            &resized_path.to_string_lossy(),
        ])
        .kill_on_drop(true);

        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), cmd.output()).await
            && out.status.success()
            && let Ok(resized_bytes) = std::fs::read(&resized_path)
            && !resized_bytes.is_empty()
            && resized_bytes.len() <= MAX_VISION_IMAGE_BYTES
        {
            return Ok(resized_bytes);
        }

        if exceeds_dim {
            let (w, h) = orig_dims.unwrap_or((0, 0));
            return Err(format!(
                "Screenshot dimensions ({w}x{h}) exceed max_dim ({max_dim}) and ffmpeg downscaling failed"
            ));
        }
    }

    if raw.len() > MAX_VISION_IMAGE_BYTES {
        return Err(format!(
            "Screenshot size ({} bytes) exceeds 8 MiB safety limit and ffmpeg resize failed",
            raw.len()
        ));
    }

    Ok(raw)
}

/// Validates a local video path strictly against SSRF schemes and virtual OS device trees.
pub fn validate_local_video_path(raw_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Video path must not be empty".to_string());
    }
    if trimmed.contains("://") || trimmed.starts_with("file:") || trimmed.starts_with('-') {
        return Err("Only local filesystem video paths are allowed (no URLs or flags)".to_string());
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME is not set to expand '~/'".to_string())?;
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    let canonical = std::fs::canonicalize(&expanded)
        .map_err(|e| format!("Local video file '{}' not found: {e}", expanded.display()))?;
    let canon_str = canonical.to_string_lossy();
    if canon_str.starts_with("/dev/")
        || canon_str.starts_with("/proc/")
        || canon_str.starts_with("/sys/")
    {
        return Err(format!("Refusing to read virtual OS path '{canon_str}'"));
    }
    let meta = std::fs::metadata(&canonical)
        .map_err(|e| format!("Failed to stat video '{}': {e}", canonical.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", canonical.display()));
    }
    if meta.len() == 0 || meta.len() > MAX_VIDEO_FILE_BYTES {
        return Err(format!(
            "Video file size ({} bytes) must be within 1..={} bytes",
            meta.len(),
            MAX_VIDEO_FILE_BYTES
        ));
    }
    Ok(canonical)
}

/// Extracts up to `max_frames` (clamped `1..=4`) downscaled keyframes from a local video via `ffmpeg`.
pub async fn extract_video_keyframes(
    video_path: &Path,
    work_dir: &Path,
    max_frames: usize,
    max_dim: u32,
    ffmpeg_bin: &str,
    ffprobe_bin: &str,
) -> Result<Vec<Vec<u8>>, String> {
    let cap = max_frames.clamp(1, MAX_VIDEO_KEYFRAMES);

    // Probe duration (best-effort) so short clips sample evenly spaced frames
    let file_input = format!("file:{}", video_path.to_string_lossy());
    let mut probe = tokio::process::Command::new(ffprobe_bin);
    probe
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            &file_input,
        ])
        .kill_on_drop(true);
    let duration_secs = tokio::time::timeout(Duration::from_secs(5), probe.output())
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<f64>()
                .ok()
        })
        .filter(|d| d.is_finite() && *d > 0.2);

    let fps_expr = match duration_secs {
        Some(dur) if dur > 1.0 => format!(
            "fps={:.4}:eof_action=pass",
            ((cap as f64) / dur).clamp(0.05, 2.0)
        ),
        _ => "fps=1:eof_action=pass".to_string(),
    };

    let vf = format!(
        "{fps_expr},scale='min({max_dim},iw)':'min({max_dim},ih)':force_original_aspect_ratio=decrease,format=yuvj420p"
    );
    let pattern = work_dir.join("frame_%02d.jpg");

    let mut cmd = tokio::process::Command::new(ffmpeg_bin);
    cmd.args([
        "-y",
        "-v",
        "error",
        "-protocol_whitelist",
        "file",
        "-i",
        &file_input,
        "-vf",
        &vf,
        "-frames:v",
        &cap.to_string(),
        "-q:v",
        "4",
        &pattern.to_string_lossy(),
    ])
    .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "Timed out extracting video keyframes with ffmpeg".to_string())?
        .map_err(|e| format!("Failed to invoke ffmpeg ('{ffmpeg_bin}'): {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "ffmpeg keyframe extraction failed: {}",
            stderr.trim()
        ));
    }

    let mut frame_paths: Vec<PathBuf> = std::fs::read_dir(work_dir)
        .map_err(|e| format!("Failed to scan extracted frames: {e}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("frame_") && n.ends_with(".jpg"))
        })
        .collect();
    frame_paths.sort();
    frame_paths.truncate(cap);

    let mut frames = Vec::with_capacity(frame_paths.len());
    for fp in frame_paths {
        let bytes = std::fs::read(&fp)
            .map_err(|e| format!("Failed to read extracted frame '{}': {e}", fp.display()))?;
        if !bytes.is_empty() && bytes.len() <= MAX_VISION_IMAGE_BYTES {
            frames.push(bytes);
        }
    }

    if frames.is_empty() {
        return Err("No keyframes could be extracted from the video".to_string());
    }
    Ok(frames)
}

/// Async trait for single-turn multimodal vision inference with explicit VRAM eviction.
pub trait VisionClient: Send + Sync {
    fn analyze_images(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> impl std::future::Future<Output = Result<String, CognitiveError>> + Send;

    fn unload(&self) -> impl std::future::Future<Output = Result<(), CognitiveError>> + Send;
}

/// Native Ollama `/api/chat` vision client (`qwen3-vl:2b`) engineered for 4 GB VRAM hardware:
/// evicts the primary text LLM before loading the VLM and sends `keep_alive: 0` immediately.
#[derive(Debug, Clone)]
pub struct OllamaVisionClient {
    endpoint: String,
    model: String,
    num_ctx: u32,
    temperature: f32,
    primary_llm: Option<Arc<OllamaLlmClient>>,
    client: Client,
}

impl OllamaVisionClient {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        let base = base_url.into().trim_end_matches('/').to_string();
        Self {
            endpoint: format!("{base}/api/chat"),
            model: model.into(),
            num_ctx: DEFAULT_VISION_NUM_CTX,
            temperature: 0.2,
            primary_llm: None,
            client: Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn with_primary_llm(mut self, primary: Arc<OllamaLlmClient>) -> Self {
        self.primary_llm = Some(primary);
        self
    }

    pub fn with_num_ctx(mut self, num_ctx: u32) -> Self {
        self.num_ctx = num_ctx.clamp(512, 4096);
        self
    }

    pub fn build_vision_request_body(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> serde_json::Value {
        json!({
            "model": self.model,
            "messages": [
                {
                    "role": "system",
                    "content": VISION_SYSTEM_PROMPT
                },
                {
                    "role": "user",
                    "content": prompt,
                    "images": images_base64
                }
            ],
            "stream": false,
            "keep_alive": 0,
            "options": {
                "num_ctx": self.num_ctx,
                "temperature": self.temperature
            }
        })
    }
}

impl VisionClient for OllamaVisionClient {
    async fn analyze_images(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> Result<String, CognitiveError> {
        if images_base64.is_empty() {
            return Err(CognitiveError::InvalidResponse(
                "At least one image is required for vision analysis".to_string(),
            ));
        }

        // Evict primary text model first so 4 GB VRAM is never shared between two resident models.
        if let Some(ref primary) = self.primary_llm {
            let _ = primary.unload().await;
        }

        let body = self.build_vision_request_body(prompt, images_base64);
        let resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Vision HTTP {status}: {err_text}"
            )));
        }

        let res_json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| CognitiveError::InvalidResponse(e.to_string()))?;
        let content = res_json["message"]["content"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CognitiveError::InvalidResponse(
                    "Ollama vision response missing non-empty message.content".to_string(),
                )
            })?;
        Ok(content.to_string())
    }

    async fn unload(&self) -> Result<(), CognitiveError> {
        let body = json!({
            "model": self.model,
            "messages": [],
            "stream": false,
            "keep_alive": 0
        });
        let resp = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| CognitiveError::ServiceUnavailable(e.to_string()))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(CognitiveError::ServiceUnavailable(format!(
                "Vision unload HTTP {status}: {err_text}"
            )));
        }
        Ok(())
    }
}

/// Deterministic mock vision client for unit and integration testing without Ollama.
pub struct MockVisionClient {
    responses: Mutex<Vec<Result<String, CognitiveError>>>,
    seen_calls: Mutex<Vec<(String, Vec<String>)>>,
    unload_count: AtomicUsize,
    delay: Mutex<Option<Duration>>,
}

impl MockVisionClient {
    pub fn with_response(text: impl Into<String>) -> Self {
        Self {
            responses: Mutex::new(vec![Ok(text.into())]),
            seen_calls: Mutex::new(Vec::new()),
            unload_count: AtomicUsize::new(0),
            delay: Mutex::new(None),
        }
    }

    pub fn with_error(err: CognitiveError) -> Self {
        Self {
            responses: Mutex::new(vec![Err(err)]),
            seen_calls: Mutex::new(Vec::new()),
            unload_count: AtomicUsize::new(0),
            delay: Mutex::new(None),
        }
    }

    pub fn with_delay(self, delay: Duration) -> Self {
        *self.delay.lock().unwrap() = Some(delay);
        self
    }

    pub fn seen_calls(&self) -> Vec<(String, Vec<String>)> {
        self.seen_calls.lock().unwrap().clone()
    }

    pub fn unload_count(&self) -> usize {
        self.unload_count.load(Ordering::SeqCst)
    }
}

impl VisionClient for MockVisionClient {
    async fn analyze_images(
        &self,
        prompt: &str,
        images_base64: &[String],
    ) -> Result<String, CognitiveError> {
        self.seen_calls
            .lock()
            .unwrap()
            .push((prompt.to_string(), images_base64.to_vec()));
        let maybe_delay = *self.delay.lock().unwrap();
        if let Some(delay) = maybe_delay {
            tokio::time::sleep(delay).await;
        }
        let mut queue = self.responses.lock().unwrap();
        if !queue.is_empty() {
            queue.remove(0)
        } else {
            Ok("Descripción visual de prueba.".to_string())
        }
    }

    async fn unload(&self) -> Result<(), CognitiveError> {
        self.unload_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::niri::MINIMAL_VALID_PNG_1X1;

    #[test]
    fn test_encode_base64_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn test_png_dimensions_parses_ihdr() {
        assert_eq!(png_dimensions(MINIMAL_VALID_PNG_1X1), Some((1, 1)));
        assert_eq!(png_dimensions(b"not a png"), None);
    }

    #[test]
    fn test_temp_work_dir_cleans_up_on_drop() {
        let dir_path;
        {
            let wd = TempWorkDir::new("unit").unwrap();
            dir_path = wd.path().to_path_buf();
            std::fs::write(dir_path.join("shot.png"), MINIMAL_VALID_PNG_1X1).unwrap();
            assert!(dir_path.join("shot.png").exists());
        }
        assert!(!dir_path.exists());
    }

    #[test]
    fn test_validate_local_video_path_rejects_urls_flags_and_virtual_paths() {
        assert!(validate_local_video_path("https://example.com/a.mp4").is_err());
        assert!(validate_local_video_path("file:///tmp/a.mp4").is_err());
        assert!(validate_local_video_path("-i /etc/passwd").is_err());
        assert!(validate_local_video_path("/dev/zero").is_err());
        assert!(validate_local_video_path("/proc/version").is_err());
    }

    #[test]
    fn test_ollama_vision_request_body_sets_keep_alive_zero_and_images() {
        let client = OllamaVisionClient::new("http://127.0.0.1:11434", "qwen3-vl:2b");
        let body = client.build_vision_request_body("¿Qué hay en pantalla?", &["AQID".to_string()]);
        assert_eq!(body["model"], "qwen3-vl:2b");
        assert_eq!(body["stream"], false);
        assert_eq!(body["keep_alive"], 0);
        assert_eq!(body["options"]["num_ctx"], DEFAULT_VISION_NUM_CTX);
        assert_eq!(body["messages"][1]["images"][0], "AQID");
    }
}
