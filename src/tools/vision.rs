use crate::cognitive::traits::ToolDefinition;
use crate::cognitive::vision::{
    DEFAULT_VIDEO_FRAME_MAX_DIM, DEFAULT_VISION_MAX_DIM, MAX_VIDEO_KEYFRAMES, TempWorkDir,
    VisionClient, encode_base64, extract_video_keyframes, prepare_image_for_vision,
    validate_local_video_path,
};
use crate::desktop::models::NiriWindow;
use crate::desktop::traits::NiriClient;
use serde_json::json;
use std::sync::Arc;

pub fn inspect_window_visual_schema() -> ToolDefinition {
    ToolDefinition {
        name: "inspect_window_visual".to_string(),
        description: "Captura bajo demanda una ventana de Niri (app GTK, Dolphin, navegador, juego, PDF) y la analiza con el modelo de visión local sin dejar imágenes ni VRAM retenidos (nota: screenshot-window en Niri 26.04 también actualiza el portapapeles)"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "description": "Qué querés saber o leer de la ventana capturada"
                },
                "window_id": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "ID numérico no negativo opcional de la ventana en Niri (por defecto la ventana enfocada)"
                },
                "window_query": {
                    "type": "string",
                    "description": "Nombre o app_id opcional para elegir una ventana específica (ej: 'dolphin', 'firefox')"
                }
            },
            "required": ["question"]
        }),
    }
}

pub fn analyze_local_video_schema() -> ToolDefinition {
    ToolDefinition {
        name: "analyze_local_video".to_string(),
        description: "Extrae hasta 4 fotogramas clave de un video local corto mediante ffmpeg y los analiza con el modelo de visión local limpiando los archivos temporales al instante"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Ruta local al archivo de video a analizar"
                },
                "question": {
                    "type": "string",
                    "description": "Pregunta sobre el contenido visual del video"
                },
                "max_frames": {
                    "type": "integer",
                    "description": "Cantidad máxima de fotogramas clave a extraer (1 a 4, por defecto 3)"
                }
            },
            "required": ["path", "question"]
        }),
    }
}

/// RAII guard ensuring `VisionClient::unload()` is dispatched even if the caller drops/cancels
/// the async inference future mid-flight (e.g., voice barge-in during a visual turn).
struct VisionUnloadGuard<V: VisionClient + 'static> {
    vision: Option<Arc<V>>,
}

impl<V: VisionClient + 'static> VisionUnloadGuard<V> {
    fn arm(vision: Arc<V>) -> Self {
        Self {
            vision: Some(vision),
        }
    }

    fn disarm(&mut self) {
        self.vision = None;
    }
}

impl<V: VisionClient + 'static> Drop for VisionUnloadGuard<V> {
    fn drop(&mut self) {
        if let Some(vision) = self.vision.take()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let _ = vision.unload().await;
            });
        }
    }
}

fn parse_optional_window_id(val: &serde_json::Value) -> Result<Option<u64>, String> {
    let Some(raw) = val.get("window_id") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_u64()
        .map(Some)
        .ok_or_else(|| "Parameter 'window_id' must be a non-negative integer".to_string())
}

/// On-demand multimodal tool handler capturing Niri windows or local video keyframes,
/// running single-turn VLM inference, evicting VRAM, and deleting all temp files via RAII.
pub struct VisionToolHandler<N: NiriClient, V: VisionClient + 'static> {
    niri: Arc<N>,
    vision: Arc<V>,
    max_dim: u32,
    video_max_dim: u32,
    ffmpeg_bin: String,
    ffprobe_bin: String,
}

impl<N: NiriClient, V: VisionClient + 'static> VisionToolHandler<N, V> {
    pub fn new(niri: Arc<N>, vision: Arc<V>) -> Self {
        Self {
            niri,
            vision,
            max_dim: DEFAULT_VISION_MAX_DIM,
            video_max_dim: DEFAULT_VIDEO_FRAME_MAX_DIM,
            ffmpeg_bin: "ffmpeg".to_string(),
            ffprobe_bin: "ffprobe".to_string(),
        }
    }

    pub fn with_max_dim(mut self, max_dim: u32) -> Self {
        self.max_dim = max_dim.clamp(256, 2048);
        self
    }

    pub fn with_ffmpeg_bins(
        mut self,
        ffmpeg_bin: impl Into<String>,
        ffprobe_bin: impl Into<String>,
    ) -> Self {
        self.ffmpeg_bin = ffmpeg_bin.into();
        self.ffprobe_bin = ffprobe_bin.into();
        self
    }

    fn pick_window(
        windows: &[NiriWindow],
        window_id: Option<u64>,
        window_query: Option<&str>,
    ) -> Result<Option<NiriWindow>, String> {
        if let Some(id) = window_id {
            if windows.is_empty() {
                return Ok(None);
            }
            let found = windows
                .iter()
                .find(|w| w.id == id)
                .cloned()
                .ok_or_else(|| format!("Window ID {id} not found in Niri"))?;
            return Ok(Some(found));
        }

        if let Some(query) = window_query.map(str::trim).filter(|s| !s.is_empty()) {
            let lower = query.to_lowercase();
            let mut matches: Vec<&NiriWindow> = windows
                .iter()
                .filter(|w| {
                    w.app_id
                        .as_deref()
                        .is_some_and(|a| a.to_lowercase().contains(&lower))
                        || w.title
                            .as_deref()
                            .is_some_and(|t| t.to_lowercase().contains(&lower))
                })
                .collect();
            matches.sort_by_key(|w| (!w.is_focused, w.workspace_id.unwrap_or(u64::MAX), w.id));
            return matches
                .first()
                .map(|w| Some((*w).clone()))
                .ok_or_else(|| format!("No Niri window matched query '{query}'"));
        }

        Ok(windows.iter().find(|w| w.is_focused).cloned())
    }

    pub async fn inspect_window_visual(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let question = val["question"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty parameter 'question'".to_string())?;
        let window_id = parse_optional_window_id(&val)?;
        let window_query = val["window_query"].as_str();

        let windows = self.niri.list_windows().await.unwrap_or_default();
        let resolved_win = Self::pick_window(&windows, window_id, window_query)?;
        let target_id = resolved_win.as_ref().map(|w| w.id).or(window_id);

        // RAII guard ensures screenshot PNG and any resized JPEG are deleted on every exit path.
        let work_dir = TempWorkDir::new("shot")?;
        let shot_path = work_dir.path().join("window.png");

        self.niri
            .screenshot_window(target_id, &shot_path)
            .await
            .map_err(|e| format!("Failed to capture Niri window screenshot: {e}"))?;

        let prepared =
            prepare_image_for_vision(&shot_path, work_dir.path(), self.max_dim, &self.ffmpeg_bin)
                .await?;
        let image_b64 = encode_base64(&prepared);

        let window_ctx = match resolved_win {
            Some(ref w) => format!(
                "Ventana '{}' (app_id: '{}', id: {}). ",
                w.title.as_deref().unwrap_or("sin título"),
                w.app_id.as_deref().unwrap_or("desconocida"),
                w.id
            ),
            None => String::new(),
        };
        let prompt = format!("{window_ctx}Pregunta del usuario: {question}");

        let mut unload_guard = VisionUnloadGuard::arm(Arc::clone(&self.vision));
        let inference_res = self.vision.analyze_images(&prompt, &[image_b64]).await;
        // Disarm drop-spawn and await explicit VRAM eviction synchronously on normal/error completion.
        unload_guard.disarm();
        let _ = self.vision.unload().await;
        // Explicit drop deletes TempWorkDir immediately before returning.
        drop(work_dir);

        inference_res.map_err(|e| format!("Vision model inference failed: {e}"))
    }

    pub async fn analyze_local_video(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
        let raw_path = val["path"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty parameter 'path'".to_string())?;
        let question = val["question"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required non-empty parameter 'question'".to_string())?;
        let max_frames = val["max_frames"]
            .as_u64()
            .map(|n| (n as usize).clamp(1, MAX_VIDEO_KEYFRAMES))
            .unwrap_or(3);

        let canonical_video = validate_local_video_path(raw_path)?;

        // RAII guard ensures all extracted video frames are deleted on every exit path.
        let work_dir = TempWorkDir::new("video")?;
        let frames = extract_video_keyframes(
            &canonical_video,
            work_dir.path(),
            max_frames,
            self.video_max_dim,
            &self.ffmpeg_bin,
            &self.ffprobe_bin,
        )
        .await?;

        let encoded: Vec<String> = frames.iter().map(|b| encode_base64(b)).collect();
        let prompt = format!(
            "Se extrajeron {} fotogramas clave en orden cronológico del video '{}'. Pregunta del usuario: {}",
            encoded.len(),
            canonical_video
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("video"),
            question
        );

        let mut unload_guard = VisionUnloadGuard::arm(Arc::clone(&self.vision));
        let inference_res = self.vision.analyze_images(&prompt, &encoded).await;
        unload_guard.disarm();
        let _ = self.vision.unload().await;
        drop(work_dir);

        inference_res.map_err(|e| format!("Vision video analysis failed: {e}"))
    }
}
