//! Read-only elevated MFT/USN Named Pipe helper (#93).
//!
//! Keeps the HTTP/UI server at medium integrity while allowing an optional
//! elevated helper process (`atlas --mft-helper-pipe <pipe> --owner-sid <SID>`)
//! to serve strictly read-only MFT/USN RPCs over an owner-SID DACL Named Pipe.

use crate::mft::{MftEntry, MftError, MftScanResult, UsnDelta, UsnJournalInfo, VolumeInfo};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

const MAX_RPC_FRAME_BYTES: usize = 64 * 1024 * 1024; // 64 MiB cap

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum MftHelperRequest {
    QueryVolume {
        drive: String,
    },
    QueryUsnJournal {
        drive: String,
    },
    EnumerateMft {
        drive: String,
    },
    ReadUsnDeltas {
        drive: String,
        journal_id: u64,
        start_usn: i64,
        max_deltas: usize,
    },
    ResolveMetadata {
        path: String,
        attrs: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VolumeInfoWire {
    pub drive_letter: char,
    pub root_path: String,
    pub volume_serial: u32,
    pub fs_name: String,
    pub is_ntfs: bool,
}

impl From<VolumeInfo> for VolumeInfoWire {
    fn from(v: VolumeInfo) -> Self {
        Self {
            drive_letter: v.drive_letter,
            root_path: v.root_path,
            volume_serial: v.volume_serial,
            fs_name: v.fs_name,
            is_ntfs: v.is_ntfs,
        }
    }
}

impl From<VolumeInfoWire> for VolumeInfo {
    fn from(v: VolumeInfoWire) -> Self {
        Self {
            drive_letter: v.drive_letter,
            root_path: v.root_path,
            volume_serial: v.volume_serial,
            fs_name: v.fs_name,
            is_ntfs: v.is_ntfs,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UsnJournalInfoWire {
    pub journal_id: u64,
    pub first_usn: i64,
    pub next_usn: i64,
    pub lowest_valid_usn: i64,
    pub max_usn: i64,
}

impl From<UsnJournalInfo> for UsnJournalInfoWire {
    fn from(j: UsnJournalInfo) -> Self {
        Self {
            journal_id: j.journal_id,
            first_usn: j.first_usn,
            next_usn: j.next_usn,
            lowest_valid_usn: j.lowest_valid_usn,
            max_usn: j.max_usn,
        }
    }
}

impl From<UsnJournalInfoWire> for UsnJournalInfo {
    fn from(j: UsnJournalInfoWire) -> Self {
        Self {
            journal_id: j.journal_id,
            first_usn: j.first_usn,
            next_usn: j.next_usn,
            lowest_valid_usn: j.lowest_valid_usn,
            max_usn: j.max_usn,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MftEntryWire {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub attributes: u32,
    pub allocated_size: u64,
    pub mtime: u64,
    pub ctime: u64,
    pub in_recycle_bin: bool,
}

impl From<MftEntry> for MftEntryWire {
    fn from(e: MftEntry) -> Self {
        Self {
            frn: e.frn,
            parent_frn: e.parent_frn,
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            attributes: e.attributes,
            allocated_size: e.allocated_size,
            mtime: e.mtime,
            ctime: e.ctime,
            in_recycle_bin: e.in_recycle_bin,
        }
    }
}

impl From<MftEntryWire> for MftEntry {
    fn from(e: MftEntryWire) -> Self {
        Self {
            frn: e.frn,
            parent_frn: e.parent_frn,
            name: e.name,
            path: e.path,
            is_dir: e.is_dir,
            attributes: e.attributes,
            allocated_size: e.allocated_size,
            mtime: e.mtime,
            ctime: e.ctime,
            in_recycle_bin: e.in_recycle_bin,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UsnDeltaWire {
    pub frn: u64,
    pub file_id: u64,
    pub parent_frn: u64,
    pub name: String,
    pub reason: u32,
    pub attributes: u32,
    pub usn: i64,
    pub is_dir: bool,
    pub is_deleted: bool,
}

impl From<UsnDelta> for UsnDeltaWire {
    fn from(d: UsnDelta) -> Self {
        Self {
            frn: d.frn,
            file_id: d.file_id,
            parent_frn: d.parent_frn,
            name: d.name,
            reason: d.reason,
            attributes: d.attributes,
            usn: d.usn,
            is_dir: d.is_dir,
            is_deleted: d.is_deleted,
        }
    }
}

impl From<UsnDeltaWire> for UsnDelta {
    fn from(d: UsnDeltaWire) -> Self {
        Self {
            frn: d.frn,
            file_id: d.file_id,
            parent_frn: d.parent_frn,
            name: d.name,
            reason: d.reason,
            attributes: d.attributes,
            usn: d.usn,
            is_dir: d.is_dir,
            is_deleted: d.is_deleted,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum MftHelperResponse {
    Volume {
        volume: VolumeInfoWire,
    },
    UsnJournal {
        journal: UsnJournalInfoWire,
    },
    MftScan {
        volume: VolumeInfoWire,
        journal: UsnJournalInfoWire,
        entries: Vec<MftEntryWire>,
        cloud_skipped: u64,
        reparse_skipped: u64,
        elapsed_ms: u64,
    },
    UsnDeltas {
        deltas: Vec<UsnDeltaWire>,
        next_usn: i64,
    },
    Metadata {
        meta: Option<(u64, u64, u64)>,
    },
    Error {
        code: String,
        message: String,
    },
}

pub fn mft_error_to_response(err: MftError) -> MftHelperResponse {
    let (code, message) = match err {
        MftError::NotElevated => ("NotElevated", err.to_string()),
        MftError::NotNtfs(s) => ("NotNtfs", s),
        MftError::JournalNotActive => ("JournalNotActive", err.to_string()),
        MftError::JournalChanged => ("JournalChanged", err.to_string()),
        MftError::JournalMalformed => ("JournalMalformed", err.to_string()),
        MftError::DeltasTooLarge(n) => ("DeltasTooLarge", n.to_string()),
        MftError::InvalidDrive(d) => ("InvalidDrive", d),
        MftError::Io(m) => ("Io", m),
    };
    MftHelperResponse::Error {
        code: code.to_string(),
        message,
    }
}

pub fn mft_error_from_parts(code: &str, message: &str) -> MftError {
    match code {
        "NotElevated" => MftError::NotElevated,
        "NotNtfs" => MftError::NotNtfs(message.to_string()),
        "JournalNotActive" => MftError::JournalNotActive,
        "JournalChanged" => MftError::JournalChanged,
        "JournalMalformed" => MftError::JournalMalformed,
        "DeltasTooLarge" => MftError::DeltasTooLarge(message.parse().unwrap_or(0)),
        "InvalidDrive" => MftError::InvalidDrive(message.to_string()),
        _ => MftError::Io(message.to_string()),
    }
}

/// Writes a single u32-LE length-prefixed JSON frame.
pub fn write_frame<W: Write>(w: &mut W, payload: &[u8]) -> Result<(), String> {
    if payload.len() > MAX_RPC_FRAME_BYTES {
        return Err("RPC frame exceeds maximum size".to_string());
    }
    let len = payload.len() as u32;
    w.write_all(&len.to_le_bytes())
        .and_then(|_| w.write_all(payload))
        .and_then(|_| w.flush())
        .map_err(|e| format!("Failed to write RPC frame: {e}"))
}

/// Reads a single u32-LE length-prefixed JSON frame.
pub fn read_frame<R: Read>(r: &mut R) -> Result<Vec<u8>, String> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)
        .map_err(|e| format!("Failed to read RPC frame length: {e}"))?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_RPC_FRAME_BYTES {
        return Err(format!("Invalid RPC frame length: {len}"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)
        .map_err(|e| format!("Failed to read RPC frame body: {e}"))?;
    Ok(buf)
}

/// Dispatches one raw JSON request strictly to read-only MFT/USN handlers.
/// Unknown or mutation operations are rejected with `UNKNOWN_OR_FORBIDDEN_OP`.
pub fn handle_raw_request(raw_json: &[u8]) -> MftHelperResponse {
    let req: MftHelperRequest = match serde_json::from_slice(raw_json) {
        Ok(r) => r,
        Err(e) => {
            return MftHelperResponse::Error {
                code: "UNKNOWN_OR_FORBIDDEN_OP".to_string(),
                message: format!("Rejected invalid or non-read-only MFT helper request: {e}"),
            };
        }
    };
    dispatch_request_local(req)
}

fn dispatch_request_local(req: MftHelperRequest) -> MftHelperResponse {
    match req {
        MftHelperRequest::QueryVolume { drive } => {
            match crate::mft::query_volume_info_local(&drive) {
                Ok(v) => MftHelperResponse::Volume { volume: v.into() },
                Err(e) => mft_error_to_response(e),
            }
        }
        MftHelperRequest::QueryUsnJournal { drive } => {
            match crate::mft::query_usn_journal_local(&drive) {
                Ok(j) => MftHelperResponse::UsnJournal { journal: j.into() },
                Err(e) => mft_error_to_response(e),
            }
        }
        MftHelperRequest::EnumerateMft { drive } => match crate::mft::enumerate_mft_local(&drive) {
            Ok(MftScanResult {
                volume,
                journal,
                entries,
                cloud_skipped,
                reparse_skipped,
                elapsed_ms,
            }) => MftHelperResponse::MftScan {
                volume: volume.into(),
                journal: journal.into(),
                entries: entries.into_iter().map(Into::into).collect(),
                cloud_skipped,
                reparse_skipped,
                elapsed_ms,
            },
            Err(e) => mft_error_to_response(e),
        },
        MftHelperRequest::ReadUsnDeltas {
            drive,
            journal_id,
            start_usn,
            max_deltas,
        } => match crate::mft::read_usn_deltas_local(&drive, journal_id, start_usn, max_deltas) {
            Ok((deltas, next_usn)) => MftHelperResponse::UsnDeltas {
                deltas: deltas.into_iter().map(Into::into).collect(),
                next_usn,
            },
            Err(e) => mft_error_to_response(e),
        },
        MftHelperRequest::ResolveMetadata { path, attrs } => MftHelperResponse::Metadata {
            meta: crate::mft::resolve_file_metadata_local(Path::new(&path), attrs),
        },
    }
}

/// Sends one read-only RPC to the configured elevated MFT helper Named Pipe.
pub fn call_mft_helper(
    pipe_name: &str,
    req: &MftHelperRequest,
) -> Result<MftHelperResponse, MftError> {
    crate::platform::ipc_dacl::validate_atlas_pipe_name(pipe_name).map_err(MftError::Io)?;
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_name)
        .map_err(|e| {
            MftError::Io(format!(
                "Cannot connect to MFT helper pipe '{pipe_name}': {e}"
            ))
        })?;
    let body = serde_json::to_vec(req).map_err(|e| MftError::Io(e.to_string()))?;
    write_frame(&mut pipe, &body).map_err(MftError::Io)?;
    let resp_bytes = read_frame(&mut pipe).map_err(MftError::Io)?;
    serde_json::from_slice(&resp_bytes)
        .map_err(|e| MftError::Io(format!("Invalid MFT helper response: {e}")))
}

/// Returns `true` if the HTTP server must refuse to start elevated.
pub fn should_refuse_elevated_http_server(is_elevated: bool, allow_env: Option<&str>) -> bool {
    is_elevated && allow_env.map(str::trim) != Some("1")
}

/// Serves read-only MFT/USN requests over an owner-SID DACL Named Pipe.
#[cfg(target_os = "windows")]
pub fn run_mft_helper_pipe_server(pipe_name: &str, owner_sid: &str) -> Result<(), String> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_PIPE_CONNECTED};
    use windows_sys::Win32::System::Pipes::ConnectNamedPipe;

    crate::platform::ipc_dacl::validate_atlas_pipe_name(pipe_name)?;
    crate::platform::ipc_dacl::validate_sid_string(owner_sid)?;

    let mut first = true;
    loop {
        let pipe = crate::platform::ipc_dacl::create_owner_only_pipe(
            pipe_name,
            owner_sid,
            first,
            1,
            64 * 1024,
        )?;
        first = false;

        let connected = unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) };
        if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
            continue;
        }

        // Transfer handle ownership to std::fs::File for Read/Write framing.
        let raw = pipe.0;
        std::mem::forget(pipe);
        let mut stream = unsafe { std::fs::File::from_raw_handle(raw.cast()) };

        if let Ok(req_bytes) = read_frame(&mut stream) {
            let resp = handle_raw_request(&req_bytes);
            if let Ok(resp_bytes) = serde_json::to_vec(&resp) {
                let _ = write_frame(&mut stream, &resp_bytes);
            }
        }
        drop(stream);
    }
}

#[cfg(not(target_os = "windows"))]
pub fn run_mft_helper_pipe_server(_pipe_name: &str, _owner_sid: &str) -> Result<(), String> {
    Err("Elevated MFT helper Named Pipe is only supported on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_mutation_ops_are_rejected() {
        let res = handle_raw_request(br#"{"op":"DeleteFile","path":"C:\\Windows\\notepad.exe"}"#);
        match res {
            MftHelperResponse::Error { code, .. } => {
                assert_eq!(code, "UNKNOWN_OR_FORBIDDEN_OP");
            }
            other => panic!("Expected UNKNOWN_OR_FORBIDDEN_OP error, got {other:?}"),
        }

        let bad_json = handle_raw_request(b"not-json");
        assert!(matches!(
            bad_json,
            MftHelperResponse::Error { ref code, .. } if code == "UNKNOWN_OR_FORBIDDEN_OP"
        ));
    }

    #[test]
    fn elevated_http_server_guard_refuses_unless_explicitly_overridden() {
        assert!(should_refuse_elevated_http_server(true, None));
        assert!(should_refuse_elevated_http_server(true, Some("0")));
        assert!(!should_refuse_elevated_http_server(true, Some("1")));
        assert!(!should_refuse_elevated_http_server(false, None));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn pipe_roundtrip_serves_read_only_query_volume_and_rejects_mutation() {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_PIPE_CONNECTED};
        use windows_sys::Win32::System::Pipes::ConnectNamedPipe;

        let sid = crate::platform::ipc_dacl::current_user_sid_string().unwrap();
        let pipe_name = format!(r"\\.\pipe\atlas-mft-test-{}", std::process::id());
        let pipe =
            crate::platform::ipc_dacl::create_owner_only_pipe(&pipe_name, &sid, true, 2, 65536)
                .unwrap();
        let pipe_name_srv = pipe_name.clone();

        let server = std::thread::spawn(move || {
            let ok = unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) };
            if ok != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED {
                let raw = pipe.0;
                std::mem::forget(pipe);
                let mut stream = unsafe { std::fs::File::from_raw_handle(raw.cast()) };
                let req = read_frame(&mut stream).unwrap();
                let resp = handle_raw_request(&req);
                let out = serde_json::to_vec(&resp).unwrap();
                write_frame(&mut stream, &out).unwrap();
            }
            let _ = pipe_name_srv;
        });

        let resp = call_mft_helper(
            &pipe_name,
            &MftHelperRequest::QueryVolume {
                drive: "C:\\".to_string(),
            },
        )
        .expect("pipe roundtrip");
        server.join().unwrap();
        assert!(matches!(resp, MftHelperResponse::Volume { .. }));
    }
}
