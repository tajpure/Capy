use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub screen_capture: bool,
    pub accessibility: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub is_locked: bool,
    pub idle_seconds: f64,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: Option<String>,
    pub url: Option<String>,
    pub document_path: Option<String>,
    pub is_incognito: bool,
    pub is_fullscreen: bool,
    #[serde(default)]
    pub window_bounds: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrBox {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureFrameResponse {
    pub status: String,
    pub diff_ratio: f64,
    pub signature_hex: String,
    pub width: usize,
    pub height: usize,
    pub snapshot_saved: bool,
    pub boxes: Vec<OcrBox>,
    pub error: Option<String>,
}

pub trait CaptureProvider {
    fn check_permissions(&self) -> Result<PermissionStatus>;
    fn poll_context(&mut self) -> Result<ContextSnapshot>;
    fn capture_and_ocr(
        &mut self,
        prev_signature: Option<&[u8]>,
        min_diff_ratio: f64,
        high_motion_ratio: f64,
        is_fullscreen: bool,
        use_fast_ocr: bool,
        window_bounds: Option<[f64; 4]>,
        snapshot_path: Option<&Path>,
    ) -> Result<CaptureFrameResponse>;
}

#[cfg(target_os = "macos")]
extern "C" {
    fn capy_macos_free_string(ptr: *mut c_char);
    fn capy_macos_check_permissions() -> *mut c_char;
    fn capy_macos_request_screen_permission() -> bool;
    fn capy_macos_get_context() -> *mut c_char;
    fn capy_macos_capture_and_ocr(
        prev_sig_ptr: *const u8,
        prev_sig_len: usize,
        min_diff_ratio: f64,
        high_motion_ratio: f64,
        is_fullscreen: bool,
        use_fast_ocr: bool,
        win_x: f64,
        win_y: f64,
        win_w: f64,
        win_h: f64,
        snapshot_path_ptr: *const c_char,
    ) -> *mut c_char;
}

#[cfg(target_os = "macos")]
fn take_swift_json<T: for<'de> Deserialize<'de>>(ptr: *mut c_char) -> Result<T> {
    if ptr.is_null() {
        return Err(anyhow!("Swift bridge returned null pointer"));
    }
    let raw_json = unsafe {
        let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        capy_macos_free_string(ptr);
        s
    };
    let parsed: T = serde_json::from_str(&raw_json)
        .map_err(|e| anyhow!("Failed to decode Swift bridge JSON: {} (payload: {})", e, raw_json))?;
    Ok(parsed)
}

pub struct MacOSCaptureProvider;

impl MacOSCaptureProvider {
    pub fn new() -> Self {
        Self
    }

    pub fn check_permissions_static() -> Result<PermissionStatus> {
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe { capy_macos_check_permissions() };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(PermissionStatus {
                screen_capture: false,
                accessibility: false,
            })
        }
    }

    pub fn request_screen_permission() -> bool {
        #[cfg(target_os = "macos")]
        {
            unsafe { capy_macos_request_screen_permission() }
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}

impl Default for MacOSCaptureProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureProvider for MacOSCaptureProvider {
    fn check_permissions(&self) -> Result<PermissionStatus> {
        Self::check_permissions_static()
    }

    fn poll_context(&mut self) -> Result<ContextSnapshot> {
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe { capy_macos_get_context() };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(anyhow!("MacOSCaptureProvider is only supported on macOS"))
        }
    }

    fn capture_and_ocr(
        &mut self,
        prev_signature: Option<&[u8]>,
        min_diff_ratio: f64,
        high_motion_ratio: f64,
        is_fullscreen: bool,
        use_fast_ocr: bool,
        window_bounds: Option<[f64; 4]>,
        snapshot_path: Option<&Path>,
    ) -> Result<CaptureFrameResponse> {
        #[cfg(target_os = "macos")]
        {
            let (sig_ptr, sig_len) = match prev_signature {
                Some(slice) if !slice.is_empty() => (slice.as_ptr(), slice.len()),
                _ => (std::ptr::null(), 0),
            };
            let c_snap = match snapshot_path {
                Some(p) => Some(CString::new(p.to_string_lossy().as_bytes())?),
                None => None,
            };
            let snap_ptr = c_snap.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            let [wx, wy, ww, wh] = window_bounds.unwrap_or([0.0, 0.0, 0.0, 0.0]);

            let ptr = unsafe {
                capy_macos_capture_and_ocr(
                    sig_ptr,
                    sig_len,
                    min_diff_ratio,
                    high_motion_ratio,
                    is_fullscreen,
                    use_fast_ocr,
                    wx,
                    wy,
                    ww,
                    wh,
                    snap_ptr,
                )
            };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (
                prev_signature,
                min_diff_ratio,
                high_motion_ratio,
                is_fullscreen,
                use_fast_ocr,
                window_bounds,
                snapshot_path,
            );
            Err(anyhow!("MacOSCaptureProvider is only supported on macOS"))
        }
    }
}

pub fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty() || hex.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for chunk in bytes.chunks_exact(2) {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}
