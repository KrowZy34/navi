use crate::desktop::error::DesktopError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

static RPC_MSG_ID: AtomicU64 = AtomicU64::new(1);

/// Diagnostic entry extracted from `vim.diagnostic.get(0)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeovimDiagnostic {
    pub line: usize,
    pub severity: u8,
    pub message: String,
}

/// Snapshot of the active Neovim buffer returned by `read_neovim_buffer` (Level 0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeovimBufferSnapshot {
    pub socket_path: String,
    pub file_path: String,
    pub filetype: String,
    pub modified: bool,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub total_lines: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub lines: Vec<String>,
    #[serde(default)]
    pub diagnostics: Vec<NeovimDiagnostic>,
}

/// Request payload for a scoped, undoable Neovim line-range replacement (`edit_neovim_buffer`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeovimScopedEdit {
    /// 1-based inclusive start line (`1..=total_lines + 1`).
    pub start_line: usize,
    /// 1-based inclusive end line (`start_line - 1` inserts before `start_line` without deleting).
    pub end_line: usize,
    /// Replacement lines inserted in place of `start_line..=end_line`.
    pub replacement_lines: Vec<String>,
    /// Optional filename suffix/path guard preventing edits to an unintended buffer.
    #[serde(default)]
    pub expected_file: Option<String>,
}

/// Result returned after applying an undoable scoped Neovim edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeovimEditResult {
    pub socket_path: String,
    pub file_path: String,
    pub start_line: usize,
    pub old_end_line: usize,
    pub inserted_lines: usize,
    pub new_total_lines: usize,
    pub modified: bool,
}

/// Minimal zero-dependency MessagePack value covering the Neovim RPC wire specification.
#[derive(Debug, Clone, PartialEq)]
pub enum MsgPackValue {
    Nil,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    Str(String),
    Bin(Vec<u8>),
    Array(Vec<MsgPackValue>),
    Map(Vec<(MsgPackValue, MsgPackValue)>),
    Ext(i8, Vec<u8>),
}

impl MsgPackValue {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(v) => Some(*v),
            Self::Int(v) if *v >= 0 => Some(*v as u64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Self::Nil)
    }
}

/// Encodes a `MsgPackValue` into wire bytes.
pub fn encode_msgpack(val: &MsgPackValue, out: &mut Vec<u8>) {
    match val {
        MsgPackValue::Nil => out.push(0xc0),
        MsgPackValue::Bool(false) => out.push(0xc2),
        MsgPackValue::Bool(true) => out.push(0xc3),
        MsgPackValue::Uint(v) => encode_uint(*v, out),
        MsgPackValue::Int(v) => {
            if *v >= 0 {
                encode_uint(*v as u64, out);
            } else if *v >= -32 {
                out.push((*v as i8) as u8);
            } else if *v >= i8::MIN as i64 {
                out.push(0xd0);
                out.push((*v as i8) as u8);
            } else if *v >= i16::MIN as i64 {
                out.push(0xd1);
                out.extend_from_slice(&(*v as i16).to_be_bytes());
            } else if *v >= i32::MIN as i64 {
                out.push(0xd2);
                out.extend_from_slice(&(*v as i32).to_be_bytes());
            } else {
                out.push(0xd3);
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        MsgPackValue::Float(f) => {
            out.push(0xcb);
            out.extend_from_slice(&f.to_be_bytes());
        }
        MsgPackValue::Str(s) => {
            let bytes = s.as_bytes();
            let len = bytes.len();
            if len <= 31 {
                out.push(0xa0 | (len as u8));
            } else if len <= u8::MAX as usize {
                out.push(0xd9);
                out.push(len as u8);
            } else if len <= u16::MAX as usize {
                out.push(0xda);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xdb);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            out.extend_from_slice(bytes);
        }
        MsgPackValue::Bin(bytes) => {
            let len = bytes.len();
            if len <= u8::MAX as usize {
                out.push(0xc4);
                out.push(len as u8);
            } else if len <= u16::MAX as usize {
                out.push(0xc5);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xc6);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            out.extend_from_slice(bytes);
        }
        MsgPackValue::Array(items) => {
            let len = items.len();
            if len <= 15 {
                out.push(0x90 | (len as u8));
            } else if len <= u16::MAX as usize {
                out.push(0xdc);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xdd);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            for item in items {
                encode_msgpack(item, out);
            }
        }
        MsgPackValue::Map(entries) => {
            let len = entries.len();
            if len <= 15 {
                out.push(0x80 | (len as u8));
            } else if len <= u16::MAX as usize {
                out.push(0xde);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xdf);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            for (k, v) in entries {
                encode_msgpack(k, out);
                encode_msgpack(v, out);
            }
        }
        MsgPackValue::Ext(ty, data) => {
            let len = data.len();
            if len <= u8::MAX as usize {
                out.push(0xc7);
                out.push(len as u8);
            } else if len <= u16::MAX as usize {
                out.push(0xc8);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xc9);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            out.push(*ty as u8);
            out.extend_from_slice(data);
        }
    }
}

fn encode_uint(v: u64, out: &mut Vec<u8>) {
    if v <= 0x7f {
        out.push(v as u8);
    } else if v <= u8::MAX as u64 {
        out.push(0xcc);
        out.push(v as u8);
    } else if v <= u16::MAX as u64 {
        out.push(0xcd);
        out.extend_from_slice(&(v as u16).to_be_bytes());
    } else if v <= u32::MAX as u64 {
        out.push(0xce);
        out.extend_from_slice(&(v as u32).to_be_bytes());
    } else {
        out.push(0xcf);
        out.extend_from_slice(&v.to_be_bytes());
    }
}

/// Decodes a single `MsgPackValue` from `buf` starting at `*pos`.
/// Returns `Ok(None)` when `buf` does not yet contain a complete message.
pub fn decode_msgpack(buf: &[u8], pos: &mut usize) -> Result<Option<MsgPackValue>, DesktopError> {
    let start = *pos;
    match decode_inner(buf, pos) {
        Ok(Some(v)) => Ok(Some(v)),
        Ok(None) => {
            *pos = start;
            Ok(None)
        }
        Err(e) => {
            *pos = start;
            Err(e)
        }
    }
}

fn read_bytes<'a>(buf: &'a [u8], pos: &mut usize, n: usize) -> Option<&'a [u8]> {
    let end = pos.checked_add(n)?;
    if end > buf.len() {
        return None;
    }
    let slice = &buf[*pos..end];
    *pos = end;
    Some(slice)
}

fn read_u8(buf: &[u8], pos: &mut usize) -> Option<u8> {
    read_bytes(buf, pos, 1).map(|b| b[0])
}

fn read_u16(buf: &[u8], pos: &mut usize) -> Option<u16> {
    read_bytes(buf, pos, 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}

fn read_u32(buf: &[u8], pos: &mut usize) -> Option<u32> {
    read_bytes(buf, pos, 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn decode_inner(buf: &[u8], pos: &mut usize) -> Result<Option<MsgPackValue>, DesktopError> {
    let Some(marker) = read_u8(buf, pos) else {
        return Ok(None);
    };

    match marker {
        0x00..=0x7f => Ok(Some(MsgPackValue::Uint(marker as u64))),
        0xe0..=0xff => Ok(Some(MsgPackValue::Int((marker as i8) as i64))),
        0xc0 => Ok(Some(MsgPackValue::Nil)),
        0xc2 => Ok(Some(MsgPackValue::Bool(false))),
        0xc3 => Ok(Some(MsgPackValue::Bool(true))),
        0xcc => Ok(read_u8(buf, pos).map(|v| MsgPackValue::Uint(v as u64))),
        0xcd => Ok(read_u16(buf, pos).map(|v| MsgPackValue::Uint(v as u64))),
        0xce => Ok(read_u32(buf, pos).map(|v| MsgPackValue::Uint(v as u64))),
        0xcf => Ok(read_bytes(buf, pos, 8)
            .map(|b| MsgPackValue::Uint(u64::from_be_bytes(b.try_into().unwrap())))),
        0xd0 => Ok(read_u8(buf, pos).map(|v| MsgPackValue::Int((v as i8) as i64))),
        0xd1 => Ok(read_bytes(buf, pos, 2)
            .map(|b| MsgPackValue::Int(i16::from_be_bytes([b[0], b[1]]) as i64))),
        0xd2 => Ok(read_bytes(buf, pos, 4)
            .map(|b| MsgPackValue::Int(i32::from_be_bytes([b[0], b[1], b[2], b[3]]) as i64))),
        0xd3 => Ok(read_bytes(buf, pos, 8)
            .map(|b| MsgPackValue::Int(i64::from_be_bytes(b.try_into().unwrap())))),
        0xca => Ok(read_bytes(buf, pos, 4)
            .map(|b| MsgPackValue::Float(f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64))),
        0xcb => Ok(read_bytes(buf, pos, 8)
            .map(|b| MsgPackValue::Float(f64::from_be_bytes(b.try_into().unwrap())))),
        0xa0..=0xbf => decode_str(buf, pos, (marker & 0x1f) as usize),
        0xd9 => match read_u8(buf, pos) {
            Some(len) => decode_str(buf, pos, len as usize),
            None => Ok(None),
        },
        0xda => match read_u16(buf, pos) {
            Some(len) => decode_str(buf, pos, len as usize),
            None => Ok(None),
        },
        0xdb => match read_u32(buf, pos) {
            Some(len) => decode_str(buf, pos, len as usize),
            None => Ok(None),
        },
        0xc4 => match read_u8(buf, pos) {
            Some(len) => {
                Ok(read_bytes(buf, pos, len as usize).map(|b| MsgPackValue::Bin(b.to_vec())))
            }
            None => Ok(None),
        },
        0xc5 => match read_u16(buf, pos) {
            Some(len) => {
                Ok(read_bytes(buf, pos, len as usize).map(|b| MsgPackValue::Bin(b.to_vec())))
            }
            None => Ok(None),
        },
        0xc6 => match read_u32(buf, pos) {
            Some(len) => {
                Ok(read_bytes(buf, pos, len as usize).map(|b| MsgPackValue::Bin(b.to_vec())))
            }
            None => Ok(None),
        },
        0x90..=0x9f => decode_array(buf, pos, (marker & 0x0f) as usize),
        0xdc => match read_u16(buf, pos) {
            Some(len) => decode_array(buf, pos, len as usize),
            None => Ok(None),
        },
        0xdd => match read_u32(buf, pos) {
            Some(len) => decode_array(buf, pos, len as usize),
            None => Ok(None),
        },
        0x80..=0x8f => decode_map(buf, pos, (marker & 0x0f) as usize),
        0xde => match read_u16(buf, pos) {
            Some(len) => decode_map(buf, pos, len as usize),
            None => Ok(None),
        },
        0xdf => match read_u32(buf, pos) {
            Some(len) => decode_map(buf, pos, len as usize),
            None => Ok(None),
        },
        0xd4 => decode_ext(buf, pos, 1),
        0xd5 => decode_ext(buf, pos, 2),
        0xd6 => decode_ext(buf, pos, 4),
        0xd7 => decode_ext(buf, pos, 8),
        0xd8 => decode_ext(buf, pos, 16),
        0xc7 => match read_u8(buf, pos) {
            Some(len) => decode_ext(buf, pos, len as usize),
            None => Ok(None),
        },
        0xc8 => match read_u16(buf, pos) {
            Some(len) => decode_ext(buf, pos, len as usize),
            None => Ok(None),
        },
        0xc9 => match read_u32(buf, pos) {
            Some(len) => decode_ext(buf, pos, len as usize),
            None => Ok(None),
        },
        other => Err(DesktopError::NeovimRpcFailed(format!(
            "Unsupported MsgPack marker: 0x{other:02x}"
        ))),
    }
}

fn decode_str(
    buf: &[u8],
    pos: &mut usize,
    len: usize,
) -> Result<Option<MsgPackValue>, DesktopError> {
    let Some(bytes) = read_bytes(buf, pos, len) else {
        return Ok(None);
    };
    Ok(Some(MsgPackValue::Str(
        String::from_utf8_lossy(bytes).into_owned(),
    )))
}

fn decode_ext(
    buf: &[u8],
    pos: &mut usize,
    len: usize,
) -> Result<Option<MsgPackValue>, DesktopError> {
    let Some(ty) = read_u8(buf, pos) else {
        return Ok(None);
    };
    let Some(bytes) = read_bytes(buf, pos, len) else {
        return Ok(None);
    };
    Ok(Some(MsgPackValue::Ext(ty as i8, bytes.to_vec())))
}

fn decode_array(
    buf: &[u8],
    pos: &mut usize,
    len: usize,
) -> Result<Option<MsgPackValue>, DesktopError> {
    let mut items = Vec::with_capacity(len.min(1024));
    for _ in 0..len {
        let Some(v) = decode_inner(buf, pos)? else {
            return Ok(None);
        };
        items.push(v);
    }
    Ok(Some(MsgPackValue::Array(items)))
}

fn decode_map(
    buf: &[u8],
    pos: &mut usize,
    len: usize,
) -> Result<Option<MsgPackValue>, DesktopError> {
    let mut entries = Vec::with_capacity(len.min(1024));
    for _ in 0..len {
        let Some(k) = decode_inner(buf, pos)? else {
            return Ok(None);
        };
        let Some(v) = decode_inner(buf, pos)? else {
            return Ok(None);
        };
        entries.push((k, v));
    }
    Ok(Some(MsgPackValue::Map(entries)))
}

/// Builds a MsgPack-RPC request frame: `[0, msgid, method, params]`.
pub fn encode_rpc_request(msgid: u64, method: &str, params: Vec<MsgPackValue>) -> Vec<u8> {
    let frame = MsgPackValue::Array(vec![
        MsgPackValue::Uint(0),
        MsgPackValue::Uint(msgid),
        MsgPackValue::Str(method.to_string()),
        MsgPackValue::Array(params),
    ]);
    let mut out = Vec::with_capacity(128);
    encode_msgpack(&frame, &mut out);
    out
}

/// Trait abstracting Neovim RPC operations for production Unix sockets and unit tests.
pub trait NeovimClient: Send + Sync {
    fn discover_sockets(&self, preferred_pids: &[i32]) -> Vec<PathBuf>;

    fn read_active_buffer(
        &self,
        socket_path: &Path,
        context_lines: usize,
    ) -> impl std::future::Future<Output = Result<NeovimBufferSnapshot, DesktopError>> + Send;

    fn apply_scoped_edit(
        &self,
        socket_path: &Path,
        edit: &NeovimScopedEdit,
    ) -> impl std::future::Future<Output = Result<NeovimEditResult, DesktopError>> + Send;
}

const READ_ACTIVE_BUFFER_LUA: &str = r#"
local ctx_arg = ...
local ctx = tonumber(ctx_arg) or 30
local buf = vim.api.nvim_get_current_buf()
local file = vim.api.nvim_buf_get_name(buf)
local ft = vim.bo[buf].filetype or ""
if ft == "" and vim.filetype and vim.filetype.match then
  ft = vim.filetype.match({ buf = buf }) or ""
end
local modified = vim.bo[buf].modified or false
local cursor = vim.api.nvim_win_get_cursor(0)
local row = cursor[1]
local col = cursor[2]
local total = vim.api.nvim_buf_line_count(buf)
local start_line = math.max(1, row - ctx)
local end_line = math.min(total, row + ctx)
local lines = vim.api.nvim_buf_get_lines(buf, start_line - 1, end_line, false)
local diags = {}
local ok, raw_diags = pcall(vim.diagnostic.get, buf)
if ok and type(raw_diags) == "table" then
  for i = 1, math.min(#raw_diags, 10) do
    local d = raw_diags[i]
    table.insert(diags, {
      line = (d.lnum or 0) + 1,
      severity = d.severity or 1,
      message = d.message or ""
    })
  end
end
return vim.json.encode({
  file_path = file,
  filetype = ft,
  modified = modified,
  cursor_line = row,
  cursor_col = col,
  total_lines = total,
  start_line = start_line,
  end_line = end_line,
  lines = lines,
  diagnostics = diags
})
"#;

const APPLY_SCOPED_EDIT_LUA: &str = r#"
local start_arg, end_arg, replacement, expected_file = ...
local start_line = tonumber(start_arg)
local end_line = tonumber(end_arg)
expected_file = expected_file or ""
if expected_file == "" then
  error("expected_file is required to prevent editing the wrong buffer")
end
-- Capture concrete buffer handle before running any OptionSet/autocmds
local buf = vim.api.nvim_get_current_buf()
local file = vim.api.nvim_buf_get_name(buf)
local normalized_file = file:gsub("\\", "/")
local normalized_expected = expected_file:gsub("\\", "/")
local file_matches = false
if normalized_expected == "[No Name]" then
  file_matches = (normalized_file == "")
elseif normalized_file == normalized_expected then
  file_matches = true
elseif #normalized_file > #normalized_expected
  and normalized_file:sub(-(#normalized_expected + 1)) == ("/" .. normalized_expected) then
  file_matches = true
end
if not file_matches then
  error("Active buffer '" .. file .. "' does not match expected_file '" .. expected_file .. "'")
end
local total = vim.api.nvim_buf_line_count(buf)
if not start_line or not end_line or start_line < 1 or start_line > total + 1 then
  error("Invalid start_line " .. tostring(start_line) .. " for buffer with " .. tostring(total) .. " lines")
end
if end_line < start_line - 1 or end_line > total then
  error("Invalid end_line " .. tostring(end_line) .. " for buffer with " .. tostring(total) .. " lines")
end
if type(replacement) ~= "table" then
  error("replacement_lines must be an array of strings")
end
-- Break undo sequence strictly for captured buffer without clobbering global &g:undolevels
-- or firing OptionSet callbacks (even on Neovim 0.9.x without equality guards).
vim.api.nvim_buf_call(buf, function()
  vim.cmd("silent! noautocmd let &g:undolevels = &g:undolevels")
end)
vim.api.nvim_buf_set_lines(buf, start_line - 1, end_line, false, replacement)
return vim.json.encode({
  file_path = file,
  start_line = start_line,
  old_end_line = end_line,
  inserted_lines = #replacement,
  new_total_lines = vim.api.nvim_buf_line_count(buf),
  modified = vim.bo[buf].modified or false
})
"#;

fn is_unix_socket(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
}

/// Parses `<appname>.<pid>.<seq>` socket names (supporting `nvim.12345.0` and custom
/// `NVIM_APPNAME` prefixes such as `lazyvim.12345.0`).
pub fn parse_nvim_socket_name(path: &Path) -> Option<(String, i32, u32)> {
    let name = path.file_name()?.to_str()?;
    let mut parts = name.split('.');
    let appname = parts.next()?;
    let pid_str = parts.next()?;
    let seq_str = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if appname.is_empty()
        || !appname
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let pid = pid_str.parse::<i32>().ok().filter(|&p| p > 0)?;
    let seq = seq_str.parse::<u32>().ok()?;
    Some((appname.to_string(), pid, seq))
}

/// Extracts PID from Neovim socket filenames (`nvim.12345.0`, `lazyvim.12345.0`, etc.).
pub fn extract_nvim_pid(path: &Path) -> Option<i32> {
    parse_nvim_socket_name(path).map(|(_, pid, _)| pid)
}

fn is_matching_nvim_socket(
    path: &Path,
    inside_nvim_tmp: bool,
    custom_appname: Option<&str>,
    preferred_pids: &[i32],
) -> bool {
    let Some((appname, pid, _seq)) = parse_nvim_socket_name(path) else {
        return false;
    };
    appname == "nvim"
        || inside_nvim_tmp
        || custom_appname.is_some_and(|custom| appname == custom)
        || preferred_pids.contains(&pid)
}

fn collect_nvim_sockets_in_dir(
    dir: &Path,
    depth: usize,
    inside_nvim_tmp: bool,
    custom_appname: Option<&str>,
    preferred_pids: &[i32],
    out: &mut Vec<PathBuf>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_unix_socket(&path)
            && is_matching_nvim_socket(&path, inside_nvim_tmp, custom_appname, preferred_pids)
        {
            out.push(path);
        } else if depth > 0
            && path.is_dir()
            && (name_str.starts_with("nvim")
                || custom_appname.is_some_and(|app| name_str.starts_with(app))
                || inside_nvim_tmp)
        {
            let next_inside = inside_nvim_tmp
                || name_str.starts_with("nvim.")
                || custom_appname.is_some_and(|app| name_str.starts_with(&format!("{app}.")));
            collect_nvim_sockets_in_dir(
                &path,
                depth - 1,
                next_inside,
                custom_appname,
                preferred_pids,
                out,
            );
        }
    }
}

/// Pure-Rust async Unix-socket MessagePack-RPC client for Neovim 0.9+ / 0.12+.
pub struct UnixNeovimClient {
    timeout: Duration,
    search_dirs: Vec<PathBuf>,
}

impl Default for UnixNeovimClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UnixNeovimClient {
    pub fn new() -> Self {
        let mut search_dirs = Vec::new();
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg.trim().is_empty()
        {
            search_dirs.push(PathBuf::from(xdg));
        }
        search_dirs.push(PathBuf::from("/tmp"));

        Self {
            timeout: Duration::from_secs(5),
            search_dirs,
        }
    }

    pub fn with_search_dirs(search_dirs: Vec<PathBuf>) -> Self {
        Self {
            timeout: Duration::from_secs(5),
            search_dirs,
        }
    }

    /// Invokes an arbitrary Neovim RPC method over Unix socket and returns the decoded result.
    pub async fn call(
        &self,
        socket_path: &Path,
        method: &str,
        params: Vec<MsgPackValue>,
    ) -> Result<MsgPackValue, DesktopError> {
        let fut = async {
            let mut stream = UnixStream::connect(socket_path).await.map_err(|e| {
                DesktopError::NeovimRpcFailed(format!(
                    "Failed to connect to '{}': {e}",
                    socket_path.display()
                ))
            })?;

            let msgid = RPC_MSG_ID.fetch_add(1, Ordering::Relaxed);
            let request = encode_rpc_request(msgid, method, params);
            stream
                .write_all(&request)
                .await
                .map_err(|e| DesktopError::NeovimRpcFailed(format!("Write failed: {e}")))?;

            let mut read_buf = Vec::with_capacity(4096);
            let mut chunk = [0u8; 4096];

            loop {
                let mut pos = 0usize;
                while pos < read_buf.len() {
                    let Some(val) = decode_msgpack(&read_buf, &mut pos)? else {
                        break;
                    };
                    read_buf.drain(..pos);
                    pos = 0;

                    if let MsgPackValue::Array(mut parts) = val
                        && parts.len() == 4
                        && parts[0].as_u64() == Some(1)
                        && parts[1].as_u64() == Some(msgid)
                    {
                        let result = parts.pop().unwrap();
                        let error = parts.pop().unwrap();
                        if !error.is_nil() {
                            return Err(DesktopError::NeovimRpcFailed(format!(
                                "Neovim RPC error: {error:?}"
                            )));
                        }
                        return Ok(result);
                    }
                }

                let n = stream
                    .read(&mut chunk)
                    .await
                    .map_err(|e| DesktopError::NeovimRpcFailed(format!("Read failed: {e}")))?;
                if n == 0 {
                    return Err(DesktopError::NeovimRpcFailed(
                        "Neovim closed RPC socket before responding".to_string(),
                    ));
                }
                read_buf.extend_from_slice(&chunk[..n]);
            }
        };

        tokio::time::timeout(self.timeout, fut).await.map_err(|_| {
            DesktopError::NeovimRpcFailed(
                "Neovim RPC timed out (mutation status unknown; re-read buffer before retrying)"
                    .to_string(),
            )
        })?
    }
}

impl NeovimClient for UnixNeovimClient {
    fn discover_sockets(&self, preferred_pids: &[i32]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut seen = HashSet::new();

        for env_var in ["NVIM", "NVIM_LISTEN_ADDRESS"] {
            if let Ok(val) = std::env::var(env_var) {
                let p = PathBuf::from(val);
                if is_unix_socket(&p) && seen.insert(p.clone()) {
                    found.push(p);
                }
            }
        }

        let custom_appname = std::env::var("NVIM_APPNAME")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut scanned = Vec::new();
        for dir in &self.search_dirs {
            collect_nvim_sockets_in_dir(
                dir,
                2,
                false,
                custom_appname.as_deref(),
                preferred_pids,
                &mut scanned,
            );
        }

        for p in scanned {
            if seen.insert(p.clone()) {
                found.push(p);
            }
        }

        // Prioritize sockets strictly in `preferred_pids` rank order (matching Kitty foreground
        // Neovim PIDs), falling back to newest mtime.
        found.sort_by(|a, b| {
            let a_rank = extract_nvim_pid(a)
                .and_then(|pid| preferred_pids.iter().position(|&p| p == pid))
                .unwrap_or(usize::MAX);
            let b_rank = extract_nvim_pid(b)
                .and_then(|pid| preferred_pids.iter().position(|&p| p == pid))
                .unwrap_or(usize::MAX);
            a_rank.cmp(&b_rank).then_with(|| {
                let a_mt = std::fs::metadata(a).and_then(|m| m.modified()).ok();
                let b_mt = std::fs::metadata(b).and_then(|m| m.modified()).ok();
                b_mt.cmp(&a_mt)
            })
        });

        found
    }

    async fn read_active_buffer(
        &self,
        socket_path: &Path,
        context_lines: usize,
    ) -> Result<NeovimBufferSnapshot, DesktopError> {
        let clamped_ctx = context_lines.clamp(5, 120) as u64;
        let res = self
            .call(
                socket_path,
                "nvim_exec_lua",
                vec![
                    MsgPackValue::Str(READ_ACTIVE_BUFFER_LUA.to_string()),
                    MsgPackValue::Array(vec![MsgPackValue::Uint(clamped_ctx)]),
                ],
            )
            .await?;

        let json_str = res.as_str().ok_or_else(|| {
            DesktopError::NeovimRpcFailed(
                "Expected JSON string from read_active_buffer".to_string(),
            )
        })?;

        #[derive(Deserialize)]
        struct RawSnapshot {
            file_path: String,
            filetype: String,
            modified: bool,
            cursor_line: usize,
            cursor_col: usize,
            total_lines: usize,
            start_line: usize,
            end_line: usize,
            lines: Vec<String>,
            #[serde(default)]
            diagnostics: Vec<NeovimDiagnostic>,
        }

        let raw: RawSnapshot = serde_json::from_str(json_str)
            .map_err(|e| DesktopError::NeovimRpcFailed(format!("Invalid snapshot JSON: {e}")))?;

        Ok(NeovimBufferSnapshot {
            socket_path: socket_path.display().to_string(),
            file_path: raw.file_path,
            filetype: raw.filetype,
            modified: raw.modified,
            cursor_line: raw.cursor_line,
            cursor_col: raw.cursor_col,
            total_lines: raw.total_lines,
            start_line: raw.start_line,
            end_line: raw.end_line,
            lines: raw.lines,
            diagnostics: raw.diagnostics,
        })
    }

    async fn apply_scoped_edit(
        &self,
        socket_path: &Path,
        edit: &NeovimScopedEdit,
    ) -> Result<NeovimEditResult, DesktopError> {
        let replacement_val = MsgPackValue::Array(
            edit.replacement_lines
                .iter()
                .map(|l| MsgPackValue::Str(l.clone()))
                .collect(),
        );
        let expected_val = MsgPackValue::Str(edit.expected_file.clone().unwrap_or_default());

        let res = self
            .call(
                socket_path,
                "nvim_exec_lua",
                vec![
                    MsgPackValue::Str(APPLY_SCOPED_EDIT_LUA.to_string()),
                    MsgPackValue::Array(vec![
                        MsgPackValue::Uint(edit.start_line as u64),
                        MsgPackValue::Uint(edit.end_line as u64),
                        replacement_val,
                        expected_val,
                    ]),
                ],
            )
            .await?;

        let json_str = res.as_str().ok_or_else(|| {
            DesktopError::NeovimRpcFailed("Expected JSON string from apply_scoped_edit".to_string())
        })?;

        #[derive(Deserialize)]
        struct RawEditResult {
            file_path: String,
            start_line: usize,
            old_end_line: usize,
            inserted_lines: usize,
            new_total_lines: usize,
            modified: bool,
        }

        let raw: RawEditResult = serde_json::from_str(json_str)
            .map_err(|e| DesktopError::NeovimRpcFailed(format!("Invalid edit JSON: {e}")))?;

        Ok(NeovimEditResult {
            socket_path: socket_path.display().to_string(),
            file_path: raw.file_path,
            start_line: raw.start_line,
            old_end_line: raw.old_end_line,
            inserted_lines: raw.inserted_lines,
            new_total_lines: raw.new_total_lines,
            modified: raw.modified,
        })
    }
}

/// Deterministic mock Neovim RPC client for unit and integration testing.
pub struct MockNeovimClient {
    sockets: Mutex<Vec<PathBuf>>,
    snapshot: Mutex<Option<NeovimBufferSnapshot>>,
    applied_edits: Mutex<Vec<(PathBuf, NeovimScopedEdit)>>,
    fail_next: Mutex<Option<DesktopError>>,
}

impl Default for MockNeovimClient {
    fn default() -> Self {
        Self::new()
    }
}

impl MockNeovimClient {
    pub fn new() -> Self {
        Self {
            sockets: Mutex::new(Vec::new()),
            snapshot: Mutex::new(None),
            applied_edits: Mutex::new(Vec::new()),
            fail_next: Mutex::new(None),
        }
    }

    pub fn with_socket_and_snapshot(socket: PathBuf, snapshot: NeovimBufferSnapshot) -> Self {
        Self {
            sockets: Mutex::new(vec![socket]),
            snapshot: Mutex::new(Some(snapshot)),
            applied_edits: Mutex::new(Vec::new()),
            fail_next: Mutex::new(None),
        }
    }

    pub fn set_fail_next(&self, err: DesktopError) {
        *self.fail_next.lock().unwrap() = Some(err);
    }

    pub fn applied_edits(&self) -> Vec<(PathBuf, NeovimScopedEdit)> {
        self.applied_edits.lock().unwrap().clone()
    }
}

impl NeovimClient for MockNeovimClient {
    fn discover_sockets(&self, _preferred_pids: &[i32]) -> Vec<PathBuf> {
        self.sockets.lock().unwrap().clone()
    }

    async fn read_active_buffer(
        &self,
        socket_path: &Path,
        _context_lines: usize,
    ) -> Result<NeovimBufferSnapshot, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        self.snapshot
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| DesktopError::NeovimNotFound(socket_path.display().to_string()))
    }

    async fn apply_scoped_edit(
        &self,
        socket_path: &Path,
        edit: &NeovimScopedEdit,
    ) -> Result<NeovimEditResult, DesktopError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        self.applied_edits
            .lock()
            .unwrap()
            .push((socket_path.to_path_buf(), edit.clone()));

        let file_path = self
            .snapshot
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.file_path.clone())
            .unwrap_or_else(|| "untitled".to_string());

        Ok(NeovimEditResult {
            socket_path: socket_path.display().to_string(),
            file_path,
            start_line: edit.start_line,
            old_end_line: edit.end_line,
            inserted_lines: edit.replacement_lines.len(),
            new_total_lines: edit.replacement_lines.len().max(edit.start_line),
            modified: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_msgpack_roundtrip_rpc_frame_and_types() {
        let frame = MsgPackValue::Array(vec![
            MsgPackValue::Uint(1),
            MsgPackValue::Uint(42),
            MsgPackValue::Nil,
            MsgPackValue::Map(vec![
                (
                    MsgPackValue::Str("file".to_string()),
                    MsgPackValue::Str("src/main.rs".to_string()),
                ),
                (MsgPackValue::Str("line".to_string()), MsgPackValue::Int(-5)),
                (
                    MsgPackValue::Str("ok".to_string()),
                    MsgPackValue::Bool(true),
                ),
                (
                    MsgPackValue::Str("buf".to_string()),
                    MsgPackValue::Ext(0, vec![1]),
                ),
            ]),
        ]);

        let mut wire = Vec::new();
        encode_msgpack(&frame, &mut wire);

        // Partial slice must cleanly return Ok(None) without advancing pos
        let mut partial_pos = 0;
        assert_eq!(
            decode_msgpack(&wire[..wire.len() - 2], &mut partial_pos).unwrap(),
            None
        );
        assert_eq!(partial_pos, 0);

        let mut pos = 0;
        let decoded = decode_msgpack(&wire, &mut pos).unwrap().unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(pos, wire.len());
    }

    #[test]
    fn test_extract_nvim_pid() {
        assert_eq!(
            extract_nvim_pid(Path::new("/run/user/1000/nvim.24812.0")),
            Some(24812)
        );
        assert_eq!(
            extract_nvim_pid(Path::new("/run/user/1000/lazyvim.9001.0")),
            Some(9001)
        );
        assert_eq!(
            extract_nvim_pid(Path::new("/tmp/nvim.edward/abc123/nvim.99.0")),
            Some(99)
        );
        assert_eq!(extract_nvim_pid(Path::new("/tmp/navi.sock")), None);
        assert_eq!(extract_nvim_pid(Path::new("/tmp/kitty-18240")), None);
    }
}
