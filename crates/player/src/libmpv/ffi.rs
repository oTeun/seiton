//! Dynamic C ABI bindings for libmpv v2 (`client.h` + `render.h`, #405, #406).
//!
//! Loaded lazily at runtime via [`libloading`] so Seiton has no link-time dependency on libmpv,
//! keeps its cold-start budget, and degrades cleanly to external mpv when the library is absent.

use std::ffi::{CStr, CString, c_char, c_double, c_int, c_ulong, c_void};
use std::fmt;
use std::path::PathBuf;
use std::ptr;

use libloading::Library;

/// Opaque libmpv client handle (`mpv_handle`).
#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

/// Opaque libmpv render context (`mpv_render_context`).
#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

// ---- C enums (client.h, render.h) ------------------------------------------------------

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE: c_int = 6;
pub const MPV_FORMAT_NODE_ARRAY: c_int = 7;
pub const MPV_FORMAT_NODE_MAP: c_int = 8;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_IDLE: c_int = 11;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

// ---- C structs -------------------------------------------------------------------------

#[repr(C)]
#[derive(Copy, Clone)]
pub union MpvNodeUnion {
    pub string: *mut c_char,
    pub flag: c_int,
    pub int64: i64,
    pub double_: c_double,
    pub list: *mut MpvNodeList,
    pub raw: *mut c_void,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct MpvNode {
    pub u: MpvNodeUnion,
    pub format: c_int,
}

#[repr(C)]
pub struct MpvNodeList {
    pub num: c_int,
    pub values: *mut MpvNode,
    pub keys: *mut *mut c_char,
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct MpvRenderParam {
    pub param_type: c_int,
    pub data: *mut c_void,
}

pub type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

// ---- Error type ------------------------------------------------------------------------

/// Failure loading or calling libmpv.
#[derive(Clone, Debug)]
pub enum LibMpvError {
    NotFound { searched: Vec<String> },
    Symbol(String),
    Mpv { code: c_int, context: &'static str },
    Init(String),
}

impl fmt::Display for LibMpvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { searched } => write!(
                f,
                "Built-in player library (libmpv) not found (tried: {})",
                searched.join(", ")
            ),
            Self::Symbol(s) => write!(f, "Incompatible libmpv library: missing symbol {s}"),
            Self::Mpv { code, context } => write!(f, "libmpv error {code} during {context}"),
            Self::Init(msg) => write!(f, "Could not start built-in player: {msg}"),
        }
    }
}

impl std::error::Error for LibMpvError {}

// ---- Dynamic symbol table --------------------------------------------------------------

type FnClientApiVersion = unsafe extern "C" fn() -> c_ulong;
type FnCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnInitialize = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type FnSetOptionString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnCommand = unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int;
type FnSetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnGetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnObserveProperty = unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int;
type FnWaitEvent = unsafe extern "C" fn(*mut MpvHandle, c_double) -> *const MpvEvent;
type FnWakeup = unsafe extern "C" fn(*mut MpvHandle);
type FnTerminateDestroy = unsafe extern "C" fn(*mut MpvHandle);
type FnFreeNodeContents = unsafe extern "C" fn(*mut MpvNode);
type FnRenderContextCreate =
    unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int;
type FnRenderContextSetUpdateCb =
    unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void);
type FnRenderContextUpdate = unsafe extern "C" fn(*mut MpvRenderContext) -> u64;
type FnRenderContextRender =
    unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int;
type FnRenderContextFree = unsafe extern "C" fn(*mut MpvRenderContext);

/// Loaded libmpv shared library and its resolved C function pointers.
pub struct LibMpv {
    // Kept alive as long as the function pointers are used.
    _lib: Library,
    pub client_api_version: FnClientApiVersion,
    pub create: FnCreate,
    pub initialize: FnInitialize,
    pub set_option_string: FnSetOptionString,
    pub command: FnCommand,
    pub set_property: FnSetProperty,
    pub set_property_string: FnSetPropertyString,
    pub get_property: FnGetProperty,
    pub observe_property: FnObserveProperty,
    pub wait_event: FnWaitEvent,
    pub wakeup: FnWakeup,
    pub terminate_destroy: FnTerminateDestroy,
    pub free_node_contents: FnFreeNodeContents,
    pub render_context_create: FnRenderContextCreate,
    pub render_context_set_update_callback: FnRenderContextSetUpdateCb,
    pub render_context_update: FnRenderContextUpdate,
    pub render_context_render: FnRenderContextRender,
    pub render_context_free: FnRenderContextFree,
}

// SAFETY: libmpv function pointers live in the loaded shared library for the lifetime of `LibMpv`,
// and libmpv itself is thread-safe for concurrent client/wakeup calls.
unsafe impl Send for LibMpv {}
// SAFETY: Same as Send — calling resolved C symbols from multiple threads is safe when libmpv's
// own threading rules are obeyed.
unsafe impl Sync for LibMpv {}

/// Candidate library paths checked in order: bundled beside the Seiton binary first, then OS
/// search paths (#405).
pub fn candidate_paths() -> Vec<String> {
    let names: &[&str] = if cfg!(target_os = "windows") {
        &["libmpv-2.dll", "mpv-2.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so"]
    };

    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for sub in [PathBuf::new(), PathBuf::from("lib")] {
            for name in names {
                let path = if sub.as_os_str().is_empty() {
                    dir.join(name)
                } else {
                    dir.join(&sub).join(name)
                };
                if path.is_file() {
                    out.push(path.to_string_lossy().into_owned());
                }
            }
        }
    }
    for name in names {
        out.push((*name).to_string());
    }
    out
}

impl LibMpv {
    /// Load `libmpv` from the first working candidate path.
    pub fn load() -> Result<Self, LibMpvError> {
        let candidates = candidate_paths();
        let mut last_err = None;
        for path in &candidates {
            // SAFETY: Loading a dynamic library by name/path via OS dlopen/LoadLibrary.
            match unsafe { Library::new(path) } {
                Ok(lib) => match Self::from_library(lib) {
                    Ok(loaded) => {
                        let (major, minor) = loaded.api_version();
                        if major == 2 {
                            return Ok(loaded);
                        }
                        tracing::debug!(
                            "Skipping libmpv at {path}: unsupported client API {major}.{minor}"
                        );
                    }
                    Err(e) => {
                        tracing::debug!("Skipping libmpv at {path}: {e}");
                    }
                },
                Err(e) => last_err = Some(e),
            }
        }
        tracing::debug!("libmpv not found ({last_err:?}); searched {candidates:?}");
        Err(LibMpvError::NotFound {
            searched: candidates,
        })
    }

    fn from_library(lib: Library) -> Result<Self, LibMpvError> {
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                // SAFETY: Each symbol signature matches libmpv's stable v2 C ABI (`client.h`,
                // `render.h`), and `_lib` is stored in `Self` so the pointer stays valid.
                let s: libloading::Symbol<'_, $ty> = unsafe { lib.get($name) }
                    .map_err(|_| LibMpvError::Symbol(String::from_utf8_lossy($name).into()))?;
                *s
            }};
        }

        let loaded = Self {
            client_api_version: sym!(b"mpv_client_api_version\0", FnClientApiVersion),
            create: sym!(b"mpv_create\0", FnCreate),
            initialize: sym!(b"mpv_initialize\0", FnInitialize),
            set_option_string: sym!(b"mpv_set_option_string\0", FnSetOptionString),
            command: sym!(b"mpv_command\0", FnCommand),
            set_property: sym!(b"mpv_set_property\0", FnSetProperty),
            set_property_string: sym!(b"mpv_set_property_string\0", FnSetPropertyString),
            get_property: sym!(b"mpv_get_property\0", FnGetProperty),
            observe_property: sym!(b"mpv_observe_property\0", FnObserveProperty),
            wait_event: sym!(b"mpv_wait_event\0", FnWaitEvent),
            wakeup: sym!(b"mpv_wakeup\0", FnWakeup),
            terminate_destroy: sym!(b"mpv_terminate_destroy\0", FnTerminateDestroy),
            free_node_contents: sym!(b"mpv_free_node_contents\0", FnFreeNodeContents),
            render_context_create: sym!(b"mpv_render_context_create\0", FnRenderContextCreate),
            render_context_set_update_callback: sym!(
                b"mpv_render_context_set_update_callback\0",
                FnRenderContextSetUpdateCb
            ),
            render_context_update: sym!(b"mpv_render_context_update\0", FnRenderContextUpdate),
            render_context_render: sym!(b"mpv_render_context_render\0", FnRenderContextRender),
            render_context_free: sym!(b"mpv_render_context_free\0", FnRenderContextFree),
            _lib: lib,
        };
        Ok(loaded)
    }

    pub fn api_version(&self) -> (u32, u32) {
        // SAFETY: `mpv_client_api_version` takes no arguments and returns `(major << 16) | minor`.
        // `c_ulong` is `u32` on Windows and `u64` on 64-bit Unix.
        #[allow(clippy::useless_conversion)]
        let v = u64::from(unsafe { (self.client_api_version)() });
        ((v >> 16) as u32, (v & 0xffff) as u32)
    }

    pub(super) fn set_option_str(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: &str,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        let cval = cstr(value)?;
        // SAFETY: `handle` is a valid live `mpv_handle` and both C strings are NUL-terminated.
        let rc = unsafe { (self.set_option_string)(handle, cname.as_ptr(), cval.as_ptr()) };
        check(rc, "mpv_set_option_string")
    }

    pub(super) fn set_property_str(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: &str,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        let cval = cstr(value)?;
        // SAFETY: `handle` is a valid live `mpv_handle` and both C strings are NUL-terminated.
        let rc = unsafe { (self.set_property_string)(handle, cname.as_ptr(), cval.as_ptr()) };
        check(rc, "mpv_set_property_string")
    }

    pub(super) fn set_property_flag(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: bool,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        let mut flag: c_int = i32::from(value);
        // SAFETY: `flag` is a valid `c_int` matching `MPV_FORMAT_FLAG`.
        let rc = unsafe {
            (self.set_property)(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_FLAG,
                (&raw mut flag).cast(),
            )
        };
        check(rc, "mpv_set_property(flag)")
    }

    pub(super) fn set_property_f64(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: f64,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        let mut v: c_double = value;
        // SAFETY: `v` is a valid `c_double` matching `MPV_FORMAT_DOUBLE`.
        let rc = unsafe {
            (self.set_property)(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&raw mut v).cast(),
            )
        };
        check(rc, "mpv_set_property(double)")
    }

    pub(super) fn set_property_i64(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: i64,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        let mut v: i64 = value;
        // SAFETY: `v` is a valid `i64` matching `MPV_FORMAT_INT64`.
        let rc = unsafe {
            (self.set_property)(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_INT64,
                (&raw mut v).cast(),
            )
        };
        check(rc, "mpv_set_property(i64)")
    }

    pub(super) fn observe(
        &self,
        handle: *mut MpvHandle,
        id: u64,
        name: &str,
        format: c_int,
    ) -> Result<(), LibMpvError> {
        let cname = cstr(name)?;
        // SAFETY: `handle` is live and `cname` is NUL-terminated.
        let rc = unsafe { (self.observe_property)(handle, id, cname.as_ptr(), format) };
        check(rc, "mpv_observe_property")
    }

    pub(super) fn run_command(
        &self,
        handle: *mut MpvHandle,
        args: &[&str],
    ) -> Result<(), LibMpvError> {
        let cargs: Vec<CString> = args.iter().map(|s| cstr(s)).collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = cargs.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        // SAFETY: `ptrs` is a NULL-terminated array of NUL-terminated C strings valid for the call.
        let rc = unsafe { (self.command)(handle, ptrs.as_ptr()) };
        check(rc, "mpv_command")
    }

    /// Read a structured property (`track-list`, `chapter-list`) into a [`serde_json::Value`].
    pub(super) fn get_property_json(
        &self,
        handle: *mut MpvHandle,
        name: &str,
    ) -> Option<serde_json::Value> {
        let cname = cstr(name).ok()?;
        let mut node = MpvNode {
            u: MpvNodeUnion { int64: 0 },
            format: MPV_FORMAT_NONE,
        };
        // SAFETY: `node` is properly initialized and freed with `mpv_free_node_contents` below.
        let rc = unsafe {
            (self.get_property)(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_NODE,
                (&raw mut node).cast(),
            )
        };
        if rc < 0 {
            return None;
        }
        // SAFETY: `node` was populated by libmpv and lives until `mpv_free_node_contents`.
        let val = unsafe { node_to_json(&node) };
        // SAFETY: Releases all heap memory allocated by libmpv inside `node`.
        unsafe { (self.free_node_contents)(&raw mut node) };
        Some(val)
    }
}

fn cstr(s: &str) -> Result<CString, LibMpvError> {
    CString::new(s).map_err(|_| LibMpvError::Init("string contains interior NUL".into()))
}

fn check(rc: c_int, context: &'static str) -> Result<(), LibMpvError> {
    if rc >= 0 {
        Ok(())
    } else {
        Err(LibMpvError::Mpv { code: rc, context })
    }
}

/// Convert a libmpv `mpv_node` tree to [`serde_json::Value`].
///
/// # Safety
/// `node` must point to a valid `mpv_node` populated by libmpv.
unsafe fn node_to_json(node: &MpvNode) -> serde_json::Value {
    match node.format {
        MPV_FORMAT_STRING => {
            // SAFETY: Union tag is `MPV_FORMAT_STRING`.
            let ptr = unsafe { node.u.string };
            if ptr.is_null() {
                serde_json::Value::Null
            } else {
                // SAFETY: `ptr` is a valid NUL-terminated C string owned by the node.
                let s = unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned();
                serde_json::Value::String(s)
            }
        }
        MPV_FORMAT_FLAG => {
            // SAFETY: Union tag is `MPV_FORMAT_FLAG`.
            serde_json::Value::Bool(unsafe { node.u.flag } != 0)
        }
        MPV_FORMAT_INT64 => {
            // SAFETY: Union tag is `MPV_FORMAT_INT64`.
            serde_json::Value::from(unsafe { node.u.int64 })
        }
        MPV_FORMAT_DOUBLE => {
            // SAFETY: Union tag is `MPV_FORMAT_DOUBLE`.
            let d = unsafe { node.u.double_ };
            serde_json::Number::from_f64(d)
                .map_or(serde_json::Value::Null, serde_json::Value::Number)
        }
        MPV_FORMAT_NODE_ARRAY => {
            // SAFETY: Union tag is `MPV_FORMAT_NODE_ARRAY`.
            let list = unsafe { node.u.list };
            if list.is_null() {
                return serde_json::Value::Array(Vec::new());
            }
            // SAFETY: `list` is non-null and points to `num` contiguous `MpvNode`s.
            let list = unsafe { &*list };
            let count = list.num.max(0) as usize;
            let mut arr = Vec::with_capacity(count);
            for i in 0..count {
                // SAFETY: `i < list.num`, valid element in `list.values`.
                let item = unsafe { &*list.values.add(i) };
                // SAFETY: Recursive conversion of valid child node.
                arr.push(unsafe { node_to_json(item) });
            }
            serde_json::Value::Array(arr)
        }
        MPV_FORMAT_NODE_MAP => {
            // SAFETY: Union tag is `MPV_FORMAT_NODE_MAP`.
            let list = unsafe { node.u.list };
            if list.is_null() {
                return serde_json::Value::Object(serde_json::Map::new());
            }
            // SAFETY: `list` is non-null with parallel `keys` and `values` arrays of length `num`.
            let list = unsafe { &*list };
            let count = list.num.max(0) as usize;
            let mut map = serde_json::Map::with_capacity(count);
            for i in 0..count {
                // SAFETY: `i < list.num` in both `keys` and `values`.
                let key_ptr = unsafe { *list.keys.add(i) };
                // SAFETY: `i < list.num`.
                let item = unsafe { &*list.values.add(i) };
                if !key_ptr.is_null() {
                    // SAFETY: `key_ptr` is a valid NUL-terminated C string.
                    let key = unsafe { CStr::from_ptr(key_ptr) }
                        .to_string_lossy()
                        .into_owned();
                    // SAFETY: Valid child node.
                    map.insert(key, unsafe { node_to_json(item) });
                }
            }
            serde_json::Value::Object(map)
        }
        _ => serde_json::Value::Null,
    }
}
