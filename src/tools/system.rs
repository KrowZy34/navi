use crate::cognitive::traits::ToolDefinition;
use serde_json::json;
use std::path::Path;

pub fn get_current_time_schema() -> ToolDefinition {
    ToolDefinition {
        name: "get_current_time".to_string(),
        description: "Obtiene la fecha y hora local actual del sistema".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn get_system_stats_schema() -> ToolDefinition {
    ToolDefinition {
        name: "get_system_stats".to_string(),
        description: "Consulta métricas reales de CPU, RAM, batería y VRAM de GPU NVIDIA"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {},
            "required": []
        }),
    }
}

pub fn control_volume_schema() -> ToolDefinition {
    ToolDefinition {
        name: "control_volume".to_string(),
        description: "Consulta o ajusta el volumen del sistema mediante PipeWire (wpctl)"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["get", "set", "up", "down", "mute", "unmute", "toggle"],
                    "description": "Acción de volumen a realizar"
                },
                "percent": {
                    "type": "integer",
                    "description": "Porcentaje (0-150) para 'set', o paso (por defecto 10) para 'up'/'down'"
                }
            },
            "required": ["action"]
        }),
    }
}

pub fn control_media_schema() -> ToolDefinition {
    ToolDefinition {
        name: "control_media".to_string(),
        description: "Consulta o controla la reproducción multimedia (playerctl: música/video)"
            .to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["status", "play-pause", "play", "pause", "next", "previous"],
                    "description": "Acción de control multimedia"
                }
            },
            "required": ["action"]
        }),
    }
}

/// Parses Linux `/proc/meminfo` and returns `(used_mib, total_mib)`.
pub fn parse_meminfo_mib(content: &str) -> Option<(u64, u64)> {
    let mut total_kib: Option<u64> = None;
    let mut avail_kib: Option<u64> = None;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        }
    }

    let total = total_kib?;
    let avail = avail_kib.unwrap_or(0).min(total);
    let used_mib = (total - avail) / 1024;
    let total_mib = total / 1024;
    Some((used_mib, total_mib))
}

/// Parses Linux `/proc/loadavg` returning the 1/5/15 minute load tuple string.
pub fn parse_loadavg(content: &str) -> Option<String> {
    let mut parts = content.split_whitespace();
    let l1 = parts.next()?;
    let l5 = parts.next()?;
    let l15 = parts.next()?;
    Some(format!("{l1}, {l5}, {l15}"))
}

/// Parses `wpctl get-volume` output (e.g. `Volume: 0.64 [MUTED]`) into human-readable Spanish.
pub fn format_wpctl_volume(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let after = trimmed.strip_prefix("Volume:")?.trim();
    let val_str = after.split_whitespace().next()?;
    let val: f32 = val_str.parse().ok()?;
    let pct = (val * 100.0).round() as u32;
    let muted = after.contains("[MUTED]");
    if muted {
        Some(format!("{pct}% (silenciado)"))
    } else {
        Some(format!("{pct}%"))
    }
}

pub async fn get_current_time() -> Result<String, String> {
    let output = tokio::process::Command::new("date")
        .arg("+%Y-%m-%d %H:%M:%S %Z")
        .output()
        .await;

    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !text.is_empty() {
                return Ok(text);
            }
        }
        _ => {}
    }

    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(format!("unix:{secs}"))
}

fn read_battery_summary() -> Option<String> {
    let ps_dir = Path::new("/sys/class/power_supply");
    let entries = std::fs::read_dir(ps_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("BAT") {
            continue;
        }
        let path = entry.path();
        let cap = std::fs::read_to_string(path.join("capacity")).ok()?;
        let status =
            std::fs::read_to_string(path.join("status")).unwrap_or_else(|_| "Unknown".to_string());
        return Some(format!("{}% ({})", cap.trim(), status.trim()));
    }
    None
}

pub async fn get_system_stats() -> Result<String, String> {
    let mut parts = Vec::new();

    if let Ok(load_str) = tokio::fs::read_to_string("/proc/loadavg").await
        && let Some(load) = parse_loadavg(&load_str)
    {
        parts.push(format!("Carga CPU (1/5/15m): {load}"));
    }

    if let Ok(mem_str) = tokio::fs::read_to_string("/proc/meminfo").await
        && let Some((used, total)) = parse_meminfo_mib(&mem_str)
    {
        parts.push(format!(
            "RAM: {:.1} GiB / {:.1} GiB",
            used as f64 / 1024.0,
            total as f64 / 1024.0
        ));
    }

    if let Some(bat) = read_battery_summary() {
        parts.push(format!("Batería: {bat}"));
    }

    if let Ok(out) = tokio::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.used,memory.total,utilization.gpu",
            "--format=csv,noheader",
        ])
        .output()
        .await
        && out.status.success()
    {
        let gpu = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !gpu.is_empty() {
            parts.push(format!("GPU NVIDIA (VRAM usada/total, uso): {gpu}"));
        }
    }

    if parts.is_empty() {
        Ok("No se pudieron leer métricas del sistema".to_string())
    } else {
        Ok(parts.join(" | "))
    }
}

pub async fn control_volume(args: &str) -> Result<String, String> {
    let val: serde_json::Value =
        serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
    let action = val["action"]
        .as_str()
        .ok_or_else(|| "Missing required parameter 'action'".to_string())?;

    match action {
        "get" => {}
        "set" => {
            let pct = val["percent"]
                .as_u64()
                .ok_or_else(|| "Missing required parameter 'percent' for action 'set'".to_string())?
                .min(150);
            let frac = format!("{:.2}", pct as f64 / 100.0);
            run_wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", &frac]).await?;
        }
        "up" => {
            let step = val["percent"].as_u64().unwrap_or(10).clamp(1, 50);
            let delta = format!("{step}%+");
            run_wpctl(&["set-volume", "-l", "1.5", "@DEFAULT_AUDIO_SINK@", &delta]).await?;
        }
        "down" => {
            let step = val["percent"].as_u64().unwrap_or(10).clamp(1, 50);
            let delta = format!("{step}%-");
            run_wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", &delta]).await?;
        }
        "mute" => {
            run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "1"]).await?;
        }
        "unmute" => {
            run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "0"]).await?;
        }
        "toggle" => {
            run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).await?;
        }
        other => return Err(format!("Unsupported volume action '{other}'")),
    }

    let out = run_wpctl(&["get-volume", "@DEFAULT_AUDIO_SINK@"]).await?;
    let formatted = format_wpctl_volume(&out).unwrap_or(out);
    Ok(format!("Volumen actual: {formatted}"))
}

async fn run_wpctl(args: &[&str]) -> Result<String, String> {
    let output = tokio::process::Command::new("wpctl")
        .args(args)
        .output()
        .await
        .map_err(|e| format!("Failed to invoke wpctl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("wpctl failed: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub async fn control_media(args: &str) -> Result<String, String> {
    let val: serde_json::Value =
        serde_json::from_str(args).map_err(|e| format!("Invalid JSON arguments: {e}"))?;
    let action = val["action"]
        .as_str()
        .ok_or_else(|| "Missing required parameter 'action'".to_string())?;

    match action {
        "status" => {
            let output = tokio::process::Command::new("playerctl")
                .args(["metadata", "--format", "{{status}}: {{artist}} - {{title}}"])
                .output()
                .await
                .map_err(|e| format!("Failed to invoke playerctl: {e}"))?;
            if !output.status.success() {
                return Ok("No hay ningún reproductor multimedia activo".to_string());
            }
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if text.is_empty() {
                Ok("No hay metadatos de reproducción disponibles".to_string())
            } else {
                Ok(text)
            }
        }
        "play-pause" | "play" | "pause" | "next" | "previous" => {
            let output = tokio::process::Command::new("playerctl")
                .arg(action)
                .output()
                .await
                .map_err(|e| format!("Failed to invoke playerctl: {e}"))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("playerctl '{}' failed: {}", action, stderr.trim()));
            }
            Ok(format!("Acción multimedia '{}' ejecutada", action))
        }
        other => Err(format!("Unsupported media action '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_meminfo_mib() {
        let sample = "\
MemTotal:       16384000 kB
MemFree:         2048000 kB
MemAvailable:    8192000 kB
";
        assert_eq!(parse_meminfo_mib(sample), Some((8000, 16000)));
        assert_eq!(parse_meminfo_mib(""), None);
    }

    #[test]
    fn test_parse_loadavg() {
        assert_eq!(
            parse_loadavg("0.42 0.31 0.25 2/812 12345\n"),
            Some("0.42, 0.31, 0.25".to_string())
        );
        assert_eq!(parse_loadavg("invalid"), None);
    }

    #[test]
    fn test_format_wpctl_volume() {
        assert_eq!(
            format_wpctl_volume("Volume: 0.90\n"),
            Some("90%".to_string())
        );
        assert_eq!(
            format_wpctl_volume("Volume: 0.64 [MUTED]\n"),
            Some("64% (silenciado)".to_string())
        );
        assert_eq!(format_wpctl_volume("bad"), None);
    }

    #[tokio::test]
    async fn test_get_current_time_returns_non_empty() {
        let now = get_current_time().await.unwrap();
        assert!(!now.trim().is_empty());
    }
}
