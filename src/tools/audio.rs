use crate::cognitive::traits::ToolDefinition;
use crate::cognitive::vision::TempWorkDir;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;

pub const DEFAULT_FINGERPRINT_SECS: u32 = 6;
pub const MIN_FINGERPRINT_SECS: u32 = 3;
pub const MAX_FINGERPRINT_SECS: u32 = 12;
const MONITOR_SAMPLE_RATE_HZ: u32 = 16_000;
const PCM16_BYTES_PER_SAMPLE: usize = 2;

/// Writes a standard 44-byte RIFF/WAVE header followed by mono 16-bit little-endian PCM data.
fn write_pcm16_mono_wav(path: &Path, sample_rate: u32, pcm_le: &[u8]) -> Result<(), String> {
    let data_bytes = pcm_le.len() & !1;
    if data_bytes == 0 {
        return Err("No PCM16 samples to write".to_string());
    }
    let data_len = u32::try_from(data_bytes)
        .map_err(|_| "Captured PCM audio exceeded WAV size limit".to_string())?;
    let riff_size = data_len
        .checked_add(36)
        .ok_or_else(|| "Captured PCM audio exceeded RIFF size limit".to_string())?;
    let byte_rate = sample_rate.saturating_mul(PCM16_BYTES_PER_SAMPLE as u32);
    let block_align: u16 = PCM16_BYTES_PER_SAMPLE as u16;

    let mut out = Vec::with_capacity(44 + data_bytes);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&pcm_le[..data_bytes]);

    std::fs::write(path, out)
        .map_err(|e| format!("Failed to write temporary WAV '{}': {e}", path.display()))
}

pub fn identify_music_schema() -> ToolDefinition {
    ToolDefinition {
        name: "identify_music".to_string(),
        description: "Identifica la canción o música que está sonando sin usar VRAM: primero consulta metadatos instantáneos de playerctl (MPRIS) y, si no hay metadatos activos, captura un fragmento corto del monitor de PipeWire y lo reconoce con songrec"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "duration_secs": {
                    "type": "integer",
                    "minimum": 3,
                    "maximum": 12,
                    "description": "Duración en segundos de la muestra del monitor de PipeWire si se usa songrec (3 a 12, por defecto 6)"
                },
                "force_fingerprint": {
                    "type": "boolean",
                    "description": "Si es true, omite playerctl y usa reconocimiento acústico songrec directo sobre el monitor de PipeWire"
                }
            },
            "required": []
        }),
    }
}

/// Structured output returned by `identify_music` (always zero VRAM).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MusicIdentification {
    pub identified: bool,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Parsed MPRIS track line returned by `playerctl -a metadata`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerctlTrack {
    pub status: String,
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
}

/// Parses `playerctl -a metadata --format '{{status}}\t{{artist}}\t{{title}}\t{{album}}'`
/// returning `(active_playing_track, first_paused_track)`.
pub fn parse_playerctl_metadata(raw: &str) -> (Option<PlayerctlTrack>, Option<PlayerctlTrack>) {
    let mut playing: Option<PlayerctlTrack> = None;
    let mut paused: Option<PlayerctlTrack> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut cols = line.split('\t');
        let status = cols.next().unwrap_or("").trim().to_string();
        let artist = cols
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let title = cols.next().unwrap_or("").trim().to_string();
        let album = cols
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if title.is_empty() {
            continue;
        }
        let track = PlayerctlTrack {
            status: status.clone(),
            artist,
            title,
            album,
        };
        if status.eq_ignore_ascii_case("Playing") {
            playing = Some(track);
            break;
        }
        if paused.is_none() && status.eq_ignore_ascii_case("Paused") {
            paused = Some(track);
        }
    }

    (playing, paused)
}

/// Parses JSON emitted by `songrec audio-file-to-recognized-song <wav>`.
pub fn parse_songrec_json(raw: &str) -> Option<MusicIdentification> {
    let val: serde_json::Value = serde_json::from_str(raw.trim()).ok()?;
    let track = val.get("track")?;
    let title = track["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let artist = track["subtitle"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let genre = track["genres"]["primary"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut album: Option<String> = None;
    let mut year: Option<String> = None;
    if let Some(sections) = track["sections"].as_array() {
        for sec in sections {
            if let Some(meta) = sec["metadata"].as_array() {
                for item in meta {
                    let key = item["title"].as_str().unwrap_or("").trim();
                    let val_text = item["text"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    if key.eq_ignore_ascii_case("Album") && album.is_none() {
                        album = val_text;
                    } else if (key.eq_ignore_ascii_case("Released")
                        || key.eq_ignore_ascii_case("Year"))
                        && year.is_none()
                    {
                        year = val_text;
                    }
                }
            }
        }
    }

    Some(MusicIdentification {
        identified: true,
        source: "songrec".to_string(),
        status: Some("Fingerprinted".to_string()),
        title: Some(title),
        artist,
        album,
        genre,
        year,
        reason: None,
        hint: None,
    })
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Checks whether a binary exists at an explicit path or anywhere in `$PATH` without spawning it.
pub fn binary_available(bin: &str) -> bool {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return false;
    }
    let candidate = Path::new(trimmed);
    if trimmed.contains(std::path::MAIN_SEPARATOR) || trimmed.contains('/') {
        return is_executable_file(candidate);
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| is_executable_file(&dir.join(trimmed)))
}

/// Async trait for zero-VRAM music recognition (`playerctl` fast path + `songrec`/PipeWire fallback).
pub trait MusicRecognizer: Send + Sync {
    fn identify(
        &self,
        duration_secs: u32,
        force_fingerprint: bool,
    ) -> impl std::future::Future<Output = Result<MusicIdentification, String>> + Send;
}

/// Production zero-VRAM recognizer combining `playerctl` (MPRIS) with bounded PipeWire monitor
/// capture (`pw-record -P '{ stream.capture.sink=true }'`) and `songrec`.
#[derive(Debug, Clone)]
pub struct CliMusicRecognizer {
    playerctl_bin: String,
    pw_record_bin: String,
    songrec_bin: String,
    playerctl_timeout: Duration,
    songrec_timeout: Duration,
}

impl Default for CliMusicRecognizer {
    fn default() -> Self {
        Self::new()
    }
}

impl CliMusicRecognizer {
    pub fn new() -> Self {
        Self {
            playerctl_bin: "playerctl".to_string(),
            pw_record_bin: "pw-record".to_string(),
            songrec_bin: "songrec".to_string(),
            playerctl_timeout: Duration::from_secs(2),
            songrec_timeout: Duration::from_secs(15),
        }
    }

    pub fn with_bins(
        mut self,
        playerctl_bin: impl Into<String>,
        pw_record_bin: impl Into<String>,
        songrec_bin: impl Into<String>,
    ) -> Self {
        self.playerctl_bin = playerctl_bin.into();
        self.pw_record_bin = pw_record_bin.into();
        self.songrec_bin = songrec_bin.into();
        self
    }

    async fn query_playerctl(&self) -> (Option<PlayerctlTrack>, Option<PlayerctlTrack>) {
        if !binary_available(&self.playerctl_bin) {
            return (None, None);
        }
        let mut cmd = tokio::process::Command::new(&self.playerctl_bin);
        cmd.args([
            "-a",
            "metadata",
            "--format",
            "{{status}}\t{{artist}}\t{{title}}\t{{album}}",
        ])
        .kill_on_drop(true);

        let Ok(Ok(out)) = tokio::time::timeout(self.playerctl_timeout, cmd.output()).await else {
            return (None, None);
        };
        if !out.status.success() {
            return (None, None);
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        parse_playerctl_metadata(&stdout)
    }
}

impl MusicRecognizer for CliMusicRecognizer {
    async fn identify(
        &self,
        duration_secs: u32,
        force_fingerprint: bool,
    ) -> Result<MusicIdentification, String> {
        let secs = duration_secs.clamp(MIN_FINGERPRINT_SECS, MAX_FINGERPRINT_SECS);
        let mut paused_hint: Option<PlayerctlTrack> = None;

        // Tier 1: Instant zero-VRAM MPRIS metadata via playerctl
        if !force_fingerprint {
            let (playing, paused) = self.query_playerctl().await;
            if let Some(track) = playing {
                return Ok(MusicIdentification {
                    identified: true,
                    source: "playerctl".to_string(),
                    status: Some(track.status),
                    title: Some(track.title),
                    artist: track.artist,
                    album: track.album,
                    genre: None,
                    year: None,
                    reason: None,
                    hint: None,
                });
            }
            paused_hint = paused;
        }

        // Tier 2: Fail fast if songrec or pw-record is unavailable BEFORE recording audio
        if !binary_available(&self.songrec_bin) {
            let paused_note = paused_hint.as_ref().map(|t| {
                format!(
                    " (hay una pista pausada en MPRIS: {} - {})",
                    t.artist.as_deref().unwrap_or("Desconocido"),
                    t.title
                )
            });
            return Ok(MusicIdentification {
                identified: false,
                source: "unavailable".to_string(),
                status: None,
                title: None,
                artist: None,
                album: None,
                genre: None,
                year: None,
                reason: Some(format!(
                    "No hay metadatos activos en playerctl y el binario '{}' no está instalado{}",
                    self.songrec_bin,
                    paused_note.unwrap_or_default()
                )),
                hint: Some(
                    "Instalá songrec (por ejemplo: cargo install songrec) para habilitar reconocimiento acústico desde el monitor de PipeWire."
                        .to_string(),
                ),
            });
        }

        if !binary_available(&self.pw_record_bin) {
            return Ok(MusicIdentification {
                identified: false,
                source: "unavailable".to_string(),
                status: None,
                title: None,
                artist: None,
                album: None,
                genre: None,
                year: None,
                reason: Some(format!(
                    "El binario '{}' de PipeWire no está disponible para capturar el monitor de audio",
                    self.pw_record_bin
                )),
                hint: Some("Verificá que pipewire-utils esté instalado en el sistema.".to_string()),
            });
        }

        // Private mode-0700 RAII directory ensures captured desktop audio is always deleted on exit.
        let work_dir = TempWorkDir::new("music")?;
        let wav_path = work_dir.path().join("monitor_sample.wav");
        let target_pcm_bytes = (secs as usize)
            .saturating_mul(MONITOR_SAMPLE_RATE_HZ as usize)
            .saturating_mul(PCM16_BYTES_PER_SAMPLE);

        // Use portable raw stdout capture (`-a -`), supported across PipeWire 0.3/1.0/1.4/1.6+
        // without relying on `-n/--sample-count` (which PipeWire 1.4.x rejects).
        let mut child = tokio::process::Command::new(&self.pw_record_bin)
            .args([
                "-P",
                "{ stream.capture.sink=true }",
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "s16",
                "-a",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("No se pudo ejecutar '{}': {e}", self.pw_record_bin))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture pw-record stdout pipe".to_string())?;
        let mut stderr = child.stderr.take();

        let rec_timeout = Duration::from_secs((secs as u64).saturating_add(5));
        let capture_deadline = tokio::time::Instant::now() + rec_timeout;
        let mut pcm_bytes = Vec::with_capacity(target_pcm_bytes.min(512 * 1024));
        let read_res = tokio::time::timeout_at(capture_deadline, async {
            let mut chunk = [0u8; 8192];
            while pcm_bytes.len() < target_pcm_bytes {
                let remaining = target_pcm_bytes - pcm_bytes.len();
                let to_read = remaining.min(chunk.len());
                let n = stdout
                    .read(&mut chunk[..to_read])
                    .await
                    .map_err(|e| format!("Error leyendo flujo de PipeWire: {e}"))?;
                if n == 0 {
                    break;
                }
                pcm_bytes.extend_from_slice(&chunk[..n]);
            }
            Ok::<(), String>(())
        })
        .await;

        let capture_complete = pcm_bytes.len() >= target_pcm_bytes;
        let read_failed = read_res.is_err() || matches!(read_res, Ok(Err(_)));
        let exit_status = if capture_complete || read_failed {
            let _ = child.start_kill();
            tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .ok()
                .and_then(Result::ok)
        } else {
            // Bound wait() if the recorder closed stdout early but stayed alive; kill and reap.
            let wait_until =
                capture_deadline.min(tokio::time::Instant::now() + Duration::from_millis(500));
            match tokio::time::timeout_at(wait_until, child.wait()).await {
                Ok(Ok(status)) => Some(status),
                _ => {
                    let _ = child.start_kill();
                    tokio::time::timeout(Duration::from_secs(1), child.wait())
                        .await
                        .ok()
                        .and_then(Result::ok)
                }
            }
        };

        let mut stderr_buf = Vec::new();
        if let Some(ref mut err_pipe) = stderr {
            let _ = tokio::time::timeout(
                Duration::from_millis(200),
                err_pipe.read_to_end(&mut stderr_buf),
            )
            .await;
        }

        match read_res {
            Err(_) if pcm_bytes.is_empty() => {
                return Err(format!(
                    "La captura del monitor de PipeWire excedió el límite de {}s",
                    rec_timeout.as_secs()
                ));
            }
            Ok(Err(e)) => return Err(e),
            _ => {}
        }

        if pcm_bytes.len() < PCM16_BYTES_PER_SAMPLE {
            if exit_status.is_some_and(|st| !st.success()) {
                let stderr_text = String::from_utf8_lossy(&stderr_buf);
                return Ok(MusicIdentification {
                    identified: false,
                    source: "unavailable".to_string(),
                    status: None,
                    title: None,
                    artist: None,
                    album: None,
                    genre: None,
                    year: None,
                    reason: Some(format!(
                        "No se pudo capturar el monitor de salida de PipeWire: {}",
                        stderr_text.trim()
                    )),
                    hint: Some(
                        "Asegurate de que PipeWire esté activo y haya audio reproduciéndose."
                            .to_string(),
                    ),
                });
            }
            return Ok(MusicIdentification {
                identified: false,
                source: "songrec".to_string(),
                status: None,
                title: None,
                artist: None,
                album: None,
                genre: None,
                year: None,
                reason: Some("La muestra capturada del monitor de PipeWire está vacía".to_string()),
                hint: None,
            });
        }

        write_pcm16_mono_wav(&wav_path, MONITOR_SAMPLE_RATE_HZ, &pcm_bytes)?;

        let mut songrec_cmd = tokio::process::Command::new(&self.songrec_bin);
        songrec_cmd
            .arg("audio-file-to-recognized-song")
            .arg(&wav_path)
            .kill_on_drop(true);

        let songrec_res = tokio::time::timeout(self.songrec_timeout, songrec_cmd.output()).await;
        // Delete captured WAV immediately after songrec returns.
        drop(work_dir);

        let songrec_out = songrec_res
            .map_err(|_| {
                format!(
                    "songrec excedió el tiempo máximo de {}s",
                    self.songrec_timeout.as_secs()
                )
            })?
            .map_err(|e| format!("No se pudo ejecutar '{}': {e}", self.songrec_bin))?;

        if !songrec_out.status.success() {
            let stderr = String::from_utf8_lossy(&songrec_out.stderr);
            return Ok(MusicIdentification {
                identified: false,
                source: "songrec".to_string(),
                status: None,
                title: None,
                artist: None,
                album: None,
                genre: None,
                year: None,
                reason: Some(format!(
                    "songrec no pudo completar el reconocimiento: {}",
                    stderr.trim()
                )),
                hint: None,
            });
        }

        let stdout = String::from_utf8_lossy(&songrec_out.stdout);
        if let Some(matched) = parse_songrec_json(&stdout) {
            return Ok(matched);
        }

        let paused_note = paused_hint.as_ref().map(|t| {
            format!(
                " (pista pausada en MPRIS: {} - {})",
                t.artist.as_deref().unwrap_or("Desconocido"),
                t.title
            )
        });
        Ok(MusicIdentification {
            identified: false,
            source: "songrec".to_string(),
            status: None,
            title: None,
            artist: None,
            album: None,
            genre: None,
            year: None,
            reason: Some(format!(
                "No se reconoció ninguna canción en los {secs}s de audio capturados{}",
                paused_note.unwrap_or_default()
            )),
            hint: None,
        })
    }
}

/// Deterministic mock recognizer for isolated unit and registry tests.
#[derive(Default)]
pub struct MockMusicRecognizer {
    responses: Mutex<Vec<Result<MusicIdentification, String>>>,
    calls: Mutex<Vec<(u32, bool)>>,
}

impl MockMusicRecognizer {
    pub fn with_response(res: MusicIdentification) -> Self {
        Self {
            responses: Mutex::new(vec![Ok(res)]),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<(u32, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

impl MusicRecognizer for MockMusicRecognizer {
    async fn identify(
        &self,
        duration_secs: u32,
        force_fingerprint: bool,
    ) -> Result<MusicIdentification, String> {
        self.calls
            .lock()
            .unwrap()
            .push((duration_secs, force_fingerprint));
        let mut queue = self.responses.lock().unwrap();
        if !queue.is_empty() {
            queue.remove(0)
        } else {
            Ok(MusicIdentification {
                identified: false,
                source: "none".to_string(),
                status: None,
                title: None,
                artist: None,
                album: None,
                genre: None,
                year: None,
                reason: Some("No canned response".to_string()),
                hint: None,
            })
        }
    }
}

/// Tool handler wrapping `MusicRecognizer` with strict argument validation.
pub struct MusicToolHandler<R: MusicRecognizer> {
    recognizer: Arc<R>,
}

impl<R: MusicRecognizer> MusicToolHandler<R> {
    pub fn new(recognizer: Arc<R>) -> Self {
        Self { recognizer }
    }

    pub async fn identify_music(&self, args: &str) -> Result<String, String> {
        let val: serde_json::Value = if args.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?
        };
        if !val.is_object() {
            return Err("Tool arguments for 'identify_music' must be a JSON object".to_string());
        }

        let duration_secs = match val.get("duration_secs") {
            None | Some(serde_json::Value::Null) => DEFAULT_FINGERPRINT_SECS,
            Some(raw) => {
                let parsed = raw.as_u64().ok_or_else(|| {
                    "Parameter 'duration_secs' must be a positive integer between 3 and 12"
                        .to_string()
                })?;
                if parsed < MIN_FINGERPRINT_SECS as u64 || parsed > MAX_FINGERPRINT_SECS as u64 {
                    return Err(format!(
                        "Parameter 'duration_secs' must be within {MIN_FINGERPRINT_SECS}..={MAX_FINGERPRINT_SECS}"
                    ));
                }
                parsed as u32
            }
        };

        let force_fingerprint = match val.get("force_fingerprint") {
            None | Some(serde_json::Value::Null) => false,
            Some(raw) => raw
                .as_bool()
                .ok_or_else(|| "Parameter 'force_fingerprint' must be a boolean".to_string())?,
        };

        let result = self
            .recognizer
            .identify(duration_secs, force_fingerprint)
            .await?;
        serde_json::to_string(&result).map_err(|e| format!("Failed to serialize music result: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_playerctl_metadata_prefers_playing_with_title() {
        let raw = "\
Paused\tOld Artist\tPaused Track\tOld Album
Playing\t\t\t
Playing\tDaft Punk\tInstant Crush\tRandom Access Memories
";
        let (playing, paused) = parse_playerctl_metadata(raw);
        let p = playing.expect("must pick playing track with non-empty title");
        assert_eq!(p.artist.as_deref(), Some("Daft Punk"));
        assert_eq!(p.title, "Instant Crush");
        assert_eq!(p.album.as_deref(), Some("Random Access Memories"));
        assert_eq!(paused.unwrap().title, "Paused Track");
    }

    #[test]
    fn test_parse_songrec_json_extracts_track_and_handles_no_match() {
        let matched_json = r#"{
            "matches": [{"id": "123"}],
            "track": {
                "title": "Greenpath",
                "subtitle": "Christopher Larkin",
                "genres": {"primary": "Soundtrack"},
                "sections": [
                    {
                        "type": "SONG",
                        "metadata": [
                            {"title": "Album", "text": "Hollow Knight (Original Soundtrack)"},
                            {"title": "Released", "text": "2017"}
                        ]
                    }
                ]
            }
        }"#;
        let parsed = parse_songrec_json(matched_json).expect("must decode valid songrec track");
        assert!(parsed.identified);
        assert_eq!(parsed.source, "songrec");
        assert_eq!(parsed.title.as_deref(), Some("Greenpath"));
        assert_eq!(parsed.artist.as_deref(), Some("Christopher Larkin"));
        assert_eq!(
            parsed.album.as_deref(),
            Some("Hollow Knight (Original Soundtrack)")
        );
        assert_eq!(parsed.genre.as_deref(), Some("Soundtrack"));
        assert_eq!(parsed.year.as_deref(), Some("2017"));

        assert!(parse_songrec_json(r#"{"matches": []}"#).is_none());
        assert!(parse_songrec_json("not json").is_none());
    }
}
