use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub screen_capture: bool,
    pub accessibility: bool,
}

impl PermissionStatus {
    pub fn all_granted(&self) -> bool {
        self.screen_capture && self.accessibility
    }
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
    pub width: usize,
    pub height: usize,
    pub boxes: Vec<OcrBox>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeychainKeyResponse {
    pub ok: bool,
    pub key_hex: Option<String>,
    pub created: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub interaction_required: bool,
}

#[derive(Debug)]
pub struct KeychainInteractionRequired;

impl std::fmt::Display for KeychainInteractionRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keychain requires authorization")
    }
}

impl std::error::Error for KeychainInteractionRequired {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApp {
    pub name: String,
    pub bundle_id: String,
    pub running: bool,
}

/// Ephemeral visible lines in the verified window's top-left coordinate space.
/// Never persist these as Vision boxes or use a missing rectangle as coverage.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AxLine {
    pub text: String,
    pub rect: Option<[f32; 4]>,
    pub coverage_safe: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AxLayout {
    pub start: usize,
    pub length: usize,
    pub lines: Vec<AxLine>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "status", content = "text", rename_all = "snake_case")]
pub enum VisibleText {
    Text(String),
    Layout(AxLayout),
    Unavailable,
    Blocked,
    Timeout,
}

impl VisibleText {
    pub(crate) fn fingerprint(&self) -> u64 {
        use crate::pipeline::fx_hash;
        match self {
            Self::Layout(page) => {
                let rows: Vec<_> = page
                    .lines
                    .iter()
                    .map(|line| {
                        (
                            &line.text,
                            line.rect.map(|r| r.map(f32::to_bits)),
                            line.coverage_safe,
                        )
                    })
                    .collect();
                fx_hash(&(page.start, page.length, rows))
            }
            Self::Text(text) => fx_hash(text),
            _ => 0,
        }
    }
}

pub struct CaptureRequest<'a> {
    pub prev_signature: Option<&'a [u8]>,
    pub min_diff_ratio: f64,
    pub high_motion_ratio: f64,
    pub is_fullscreen: bool,
    pub use_fast_ocr: bool,
    pub has_visible_text: bool,
    /// Nonempty only for the opt-in Balanced experiment. No raw text crosses back.
    pub covered_rects: &'a [[f32; 4]],
    pub window_bounds: Option<[f64; 4]>,
    pub snapshot: Option<&'a mut Vec<u8>>,
}

pub trait CaptureProvider {
    fn change_notifications_ready(&self) -> bool {
        false
    }
    fn light_state(&mut self) -> Option<(bool, f64)> {
        None
    }
    fn visible_text(&mut self) -> Result<VisibleText> {
        Ok(VisibleText::Unavailable)
    }
    fn visible_layout(&mut self) -> Result<VisibleText> {
        self.visible_text()
    }
    fn window_id(&self) -> Option<u32> {
        None
    }
    fn take_signature(&mut self) -> Option<Vec<u8>> {
        None
    }
    fn context_valid(&mut self, _ctx: &ContextSnapshot) -> Result<bool> {
        Ok(true)
    }
    fn timings(&self) -> [u64; 5] {
        [0; 5]
    }

    fn check_permissions(&self) -> Result<PermissionStatus>;
    fn poll_context(&mut self) -> Result<ContextSnapshot>;
    fn poll_lite_context(&mut self) -> Result<ContextSnapshot> {
        self.poll_context()
    }
    fn capture_and_ocr(&mut self, request: CaptureRequest<'_>) -> Result<CaptureFrameResponse>;
}

#[cfg(target_os = "macos")]
extern "C" {
    fn capy_reading_blocks(bytes: *const u8, length: usize) -> *mut c_char;
    fn capy_macos_free_string(ptr: *mut c_char);
    fn capy_macos_check_permissions() -> *mut c_char;
    fn capy_macos_request_screen_permission() -> bool;
    fn capy_macos_request_accessibility_permission() -> bool;
    fn capy_idle_state() -> f64;
    fn capy_notifications_ready() -> bool;
    fn capy_visible_text(spatial: bool) -> *mut c_char;
    fn capy_window_id() -> u32;
    fn capy_timings(values: *mut u64);
    fn capy_macos_get_context(lite: bool) -> *mut c_char;
    fn capy_macos_capture_and_ocr(
        prev_sig_ptr: *const u8,
        prev_sig_len: usize,
        min_diff_ratio: f64,
        high_motion_ratio: f64,
        is_fullscreen: bool,
        use_fast_ocr: bool,
        has_visible_text: bool,
        rects: *const f32,
        rect_count: usize,
        win_x: f64,
        win_y: f64,
        win_w: f64,
        win_h: f64,
        signature: *mut std::ffi::c_void,
        snapshot: *mut std::ffi::c_void,
        sink: ByteSink,
    ) -> *mut c_char;
    fn capy_macos_get_or_create_db_key(
        service_ptr: *const c_char,
        account_ptr: *const c_char,
        sibling_bin_ptr: *const c_char,
        create_if_missing: bool,
        allow_interaction: bool,
    ) -> *mut c_char;
    fn capy_macos_list_installed_apps() -> *mut c_char;
    fn capy_macos_delete_db_key(service_ptr: *const c_char, account_ptr: *const c_char) -> i32;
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
        .map_err(|e| anyhow!("Failed to decode Swift bridge JSON: {}", e))?;
    Ok(parsed)
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ReadingBlock {
    pub style: String,
    pub text: String,
}

pub(crate) fn reading_blocks(
    bundle: &str,
    text: Option<&str>,
    boxes: Option<&[OcrBox]>,
) -> Result<Vec<ReadingBlock>> {
    #[cfg(target_os = "macos")]
    {
        #[derive(Serialize)]
        struct Input<'a> {
            bundle: &'a str,
            text: Option<&'a str>,
            boxes: Option<&'a [OcrBox]>,
        }
        let data = serde_json::to_vec(&Input {
            bundle,
            text,
            boxes,
        })?;
        // Swift decodes the borrowed bytes synchronously and returns owned JSON.
        take_swift_json(unsafe { capy_reading_blocks(data.as_ptr(), data.len()) })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (bundle, text, boxes);
        Err(anyhow!("Shuttle reading layout requires macOS"))
    }
}

pub struct MacOSCaptureProvider {
    signature: Vec<u8>,
}

impl MacOSCaptureProvider {
    pub fn new() -> Self {
        Self {
            signature: Vec::new(),
        }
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

    pub fn request_accessibility_permission() -> bool {
        #[cfg(target_os = "macos")]
        {
            unsafe { capy_macos_request_accessibility_permission() }
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// Prompt for both required macOS permissions (Screen Recording & Accessibility).
    /// Returns `true` only when both are granted.
    pub fn request_required_permissions() -> bool {
        Self::request_permission_status().all_granted()
    }

    pub(crate) fn request_permission_status() -> PermissionStatus {
        PermissionStatus {
            screen_capture: Self::request_screen_permission(),
            accessibility: Self::request_accessibility_permission(),
        }
    }

    /// List all installed macOS applications (`/Applications`, `/System/Applications`, `~/Applications`)
    /// plus currently running regular GUI applications, sorted alphabetically by display name.
    pub fn list_installed_apps() -> Result<Vec<InstalledApp>> {
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe { capy_macos_list_installed_apps() };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(Vec::new())
        }
    }

    /// Delete the database key from the login keychain.
    /// Returns `Ok(true)` when removed and `Ok(false)` when no key existed.
    pub(crate) fn delete_db_key(service: &str, account: &str) -> Result<bool> {
        #[cfg(target_os = "macos")]
        {
            const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
            let c_service = CString::new(service)?;
            let c_account = CString::new(account)?;
            let status =
                unsafe { capy_macos_delete_db_key(c_service.as_ptr(), c_account.as_ptr()) };
            match status {
                0 => Ok(true),
                ERR_SEC_ITEM_NOT_FOUND => Ok(false),
                other => Err(anyhow!("Keychain delete failed (OSStatus {other})")),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (service, account);
            Ok(false)
        }
    }

    pub(crate) fn db_key(
        service: &str,
        account: &str,
        sibling_bin: Option<&Path>,
        create_if_missing: bool,
        allow_interaction: bool,
    ) -> Result<String> {
        #[cfg(target_os = "macos")]
        {
            let c_service = CString::new(service)?;
            let c_account = CString::new(account)?;
            let c_sibling = match sibling_bin {
                Some(p) => Some(CString::new(p.to_string_lossy().as_bytes())?),
                None => None,
            };
            let sib_ptr = c_sibling.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            let ptr = unsafe {
                capy_macos_get_or_create_db_key(
                    c_service.as_ptr(),
                    c_account.as_ptr(),
                    sib_ptr,
                    create_if_missing,
                    allow_interaction,
                )
            };
            let resp: KeychainKeyResponse = take_swift_json(ptr)?;
            if resp.interaction_required {
                return Err(KeychainInteractionRequired.into());
            }
            if resp.ok {
                if let Some(hex) = resp.key_hex {
                    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Ok(hex);
                    }
                }
                return Err(anyhow!("Keychain returned malformed database key"));
            }
            Err(anyhow!(
                "{}",
                resp.error
                    .unwrap_or_else(|| "Unknown macOS Keychain error".to_string())
            ))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (
                service,
                account,
                sibling_bin,
                create_if_missing,
                allow_interaction,
            );
            Err(anyhow!(
                "macOS Keychain DB key storage is only supported on macOS; set CAPY_DB_KEY"
            ))
        }
    }
}

impl Default for MacOSCaptureProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureProvider for MacOSCaptureProvider {
    #[cfg(target_os = "macos")]
    fn change_notifications_ready(&self) -> bool {
        unsafe { capy_notifications_ready() }
    }

    #[cfg(target_os = "macos")]
    fn poll_lite_context(&mut self) -> Result<ContextSnapshot> {
        take_swift_json(unsafe { capy_macos_get_context(true) })
    }

    fn take_signature(&mut self) -> Option<Vec<u8>> {
        (!self.signature.is_empty()).then(|| std::mem::take(&mut self.signature))
    }

    #[cfg(target_os = "macos")]
    fn light_state(&mut self) -> Option<(bool, f64)> {
        let idle = unsafe { capy_idle_state() };
        Some((idle < 0., idle.max(0.)))
    }

    #[cfg(target_os = "macos")]
    fn visible_text(&mut self) -> Result<VisibleText> {
        take_swift_json(unsafe { capy_visible_text(false) })
    }

    #[cfg(target_os = "macos")]
    fn visible_layout(&mut self) -> Result<VisibleText> {
        take_swift_json(unsafe { capy_visible_text(true) })
    }

    #[cfg(target_os = "macos")]
    fn window_id(&self) -> Option<u32> {
        Some(unsafe { capy_window_id() })
    }

    #[cfg(target_os = "macos")]
    fn context_valid(&mut self, ctx: &ContextSnapshot) -> Result<bool> {
        let id = self.window_id();
        let next = if ctx.app_bundle_id == "com.apple.TextEdit" {
            self.poll_lite_context()?
        } else {
            self.poll_context()?
        };
        Ok(id != Some(0)
            && id == self.window_id()
            && !next.is_locked
            && !next.is_incognito
            && ctx.app_bundle_id == next.app_bundle_id
            && ctx.window_title == next.window_title
            && ctx.url == next.url
            && ctx.window_bounds == next.window_bounds
            && ctx.document_path == next.document_path)
    }

    #[cfg(target_os = "macos")]
    fn timings(&self) -> [u64; 5] {
        let mut times = [0; 5];
        unsafe { capy_timings(times.as_mut_ptr()) };
        times
    }

    fn check_permissions(&self) -> Result<PermissionStatus> {
        Self::check_permissions_static()
    }

    fn poll_context(&mut self) -> Result<ContextSnapshot> {
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe { capy_macos_get_context(false) };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(anyhow!("MacOSCaptureProvider is only supported on macOS"))
        }
    }

    fn capture_and_ocr(&mut self, request: CaptureRequest<'_>) -> Result<CaptureFrameResponse> {
        #[cfg(target_os = "macos")]
        {
            let CaptureRequest {
                prev_signature,
                min_diff_ratio,
                high_motion_ratio,
                is_fullscreen,
                use_fast_ocr,
                has_visible_text,
                covered_rects,
                window_bounds,
                snapshot,
            } = request;
            self.signature.clear();
            let (sig_ptr, sig_len) = match prev_signature {
                Some(slice) if !slice.is_empty() => (slice.as_ptr(), slice.len()),
                _ => (std::ptr::null(), 0),
            };
            let snap_ptr = snapshot.map_or(std::ptr::null_mut(), |data| data as *mut Vec<u8>);
            let [wx, wy, ww, wh] = window_bounds.unwrap_or([0.0, 0.0, 0.0, 0.0]);

            let ptr = unsafe {
                capy_macos_capture_and_ocr(
                    sig_ptr,
                    sig_len,
                    min_diff_ratio,
                    high_motion_ratio,
                    is_fullscreen,
                    use_fast_ocr,
                    has_visible_text,
                    covered_rects.as_ptr().cast(),
                    covered_rects.len(),
                    wx,
                    wy,
                    ww,
                    wh,
                    (&mut self.signature as *mut Vec<u8>).cast(),
                    snap_ptr.cast(),
                    receive_bytes,
                )
            };
            take_swift_json(ptr)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = request;
            Err(anyhow!("MacOSCaptureProvider is only supported on macOS"))
        }
    }
}

pub fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for chunk in bytes.as_chunks::<2>().0 {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

#[cfg(target_os = "macos")]
type ByteSink = unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, usize);

#[cfg(target_os = "macos")]
unsafe extern "C" fn receive_bytes(out: *mut std::ffi::c_void, bytes: *const u8, len: usize) {
    // Swift calls synchronously with its Data borrowed for the callback. The
    // caller supplies the only live mutable reference to the output buffer.
    unsafe { (*out.cast::<Vec<u8>>()).extend_from_slice(std::slice::from_raw_parts(bytes, len)) }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn capy_media_key(input: *const u8, output: *mut u8, audio: bool);
    fn capy_media_crypt(
        seal: bool,
        key: *const u8,
        aad: *const u8,
        aad_len: usize,
        input: *const u8,
        len: usize,
        out: *mut std::ffi::c_void,
        sink: ByteSink,
    ) -> bool;
    fn capy_frame_jpeg(
        input: *const u8,
        len: usize,
        max_size: u32,
        quality: u8,
        out: *mut std::ffi::c_void,
        sink: ByteSink,
    ) -> bool;
}

#[cfg(target_os = "macos")]
pub(crate) fn derive_media_key(key: &[u8; 32], audio: bool) -> [u8; 32] {
    let mut output = [0; 32];
    unsafe { capy_media_key(key.as_ptr(), output.as_mut_ptr(), audio) };
    output
}

#[cfg(target_os = "macos")]
pub(crate) fn crypt_media(seal: bool, key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::<u8>::new();
    let ok = unsafe {
        capy_media_crypt(
            seal,
            key.as_ptr(),
            aad.as_ptr(),
            aad.len(),
            data.as_ptr(),
            data.len(),
            std::ptr::from_mut(&mut out).cast(),
            receive_bytes,
        )
    };
    anyhow::ensure!(ok, "Media encryption or authentication failed");
    Ok(out)
}

#[cfg(target_os = "macos")]
pub(crate) fn frame_jpeg(data: &[u8], max_size: u32, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::<u8>::new();
    let ok = unsafe {
        capy_frame_jpeg(
            data.as_ptr(),
            data.len(),
            max_size,
            quality.clamp(10, 100),
            std::ptr::from_mut(&mut out).cast(),
            receive_bytes,
        )
    };
    ok.then_some(out)
}
