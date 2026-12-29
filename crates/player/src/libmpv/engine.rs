//! Dedicated libmpv player thread emitting [`PlayerEvent`]s and BGRA video frames (#406).

use std::ffi::{CStr, c_char, c_double, c_int, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::{Receiver, Sender};

use super::ffi::{
    LibMpv, LibMpvError, MPV_END_FILE_REASON_EOF, MPV_END_FILE_REASON_ERROR,
    MPV_END_FILE_REASON_QUIT, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_IDLE,
    MPV_EVENT_NONE, MPV_EVENT_PROPERTY_CHANGE, MPV_EVENT_SHUTDOWN, MPV_EVENT_VIDEO_RECONFIG,
    MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_FORMAT_INT64, MPV_FORMAT_STRING,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_SW_FORMAT, MPV_RENDER_PARAM_SW_POINTER, MPV_RENDER_PARAM_SW_SIZE,
    MPV_RENDER_PARAM_SW_STRIDE, MPV_RENDER_UPDATE_FRAME, MpvEventEndFile, MpvEventProperty,
    MpvHandle, MpvRenderContext, MpvRenderParam,
};
use super::model::{
    Chapter, SharedFrame, Track, TrackKind, TrackPreference, VideoFrame, fit_frame_size, pick_track,
};
use crate::mpv::{PlayerEvent, Stop};

// Observed property reply_userdata ids.
const OBS_PATH: u64 = 1;
const OBS_TITLE: u64 = 2;
const OBS_TIME_POS: u64 = 3;
const OBS_DURATION: u64 = 4;
const OBS_PAUSE: u64 = 5;
const OBS_IDLE: u64 = 6;
const OBS_EOF: u64 = 7;
const OBS_VOLUME: u64 = 8;
const OBS_MUTE: u64 = 9;
const OBS_TRACK_COUNT: u64 = 10;
const OBS_CHAPTER_COUNT: u64 = 11;
const OBS_DWIDTH: u64 = 12;
const OBS_DHEIGHT: u64 = 13;
const OBS_SID: u64 = 14;
const OBS_AID: u64 = 15;
const OBS_PAUSED_FOR_CACHE: u64 = 16;

/// Commands sent from the app to the built-in libmpv engine.
#[derive(Clone, Debug)]
pub enum EmbeddedCommand {
    Load {
        path: String,
        start: f64,
        sub_pref: Option<TrackPreference>,
        audio_pref: Option<TrackPreference>,
    },
    Pause(bool),
    TogglePause,
    Seek(f64),
    SeekRelative(f64),
    SetVolume(f64),
    SetMute(bool),
    SetSubTrack(Option<i64>),
    SetAudioTrack(i64),
    /// Hint for the desired maximum video render dimensions in physical pixels.
    SetRenderSize {
        width: u32,
        height: u32,
    },
    /// Stop the current file without tearing down libmpv.
    Stop,
    /// Tear down libmpv and exit the worker thread.
    Quit,
}

/// Events emitted by the built-in libmpv engine.
#[derive(Clone, Debug)]
pub enum EmbeddedEvent {
    /// Standard player event shared with external mpv (`session.rs` works unchanged).
    Player(PlayerEvent),
    TracksChanged(Vec<Track>),
    ChaptersChanged(Vec<Chapter>),
    VolumeChanged {
        volume: f64,
        muted: bool,
    },
    VideoSizeChanged {
        width: u32,
        height: u32,
    },
    /// A new video frame is stored in [`SharedFrame`] (monotonic sequence number).
    FrameReady(u64),
    /// Network/stream cache stall state (`paused-for-cache`, #401, #412).
    Buffering(bool),
    Error(String),
}

/// Wakes the libmpv thread without waiting for `mpv_wait_event`'s timeout.
///
/// The mutex guards `handle` across both `mpv_wakeup` and `mpv_terminate_destroy`, eliminating
/// any use-after-free window during shutdown.
struct WakeToken {
    lib: Arc<LibMpv>,
    handle: Mutex<Option<*mut MpvHandle>>,
}

// SAFETY: `mpv_wakeup` is explicitly thread-safe in libmpv's C API while `handle` is alive,
// and `handle` is cleared under the mutex before `mpv_terminate_destroy` runs.
unsafe impl Send for WakeToken {}
// SAFETY: Same as Send — only `mpv_wakeup` is called through `WakeToken` while holding the mutex.
unsafe impl Sync for WakeToken {}

impl WakeToken {
    fn wake(&self) {
        if let Ok(guard) = self.handle.lock()
            && let Some(h) = *guard
        {
            // SAFETY: Holding `self.handle` guarantees `cleanup` cannot call
            // `mpv_terminate_destroy` until this `mpv_wakeup` returns.
            unsafe { (self.lib.wakeup)(h) };
        }
    }

    fn invalidate(&self) {
        if let Ok(mut guard) = self.handle.lock() {
            *guard = None;
        }
    }
}

/// Callback context handed to `mpv_render_context_set_update_callback`.
struct RenderNotify {
    needs_render: AtomicBool,
    wake: Arc<WakeToken>,
}

/// Called by libmpv on an internal decoder/VO thread whenever a new frame is ready to render.
///
/// # Safety
/// `ctx` must be a valid pointer to [`RenderNotify`] kept alive until the render context is freed.
unsafe extern "C" fn on_render_update(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: `ctx` points to `RenderNotify` owned by the player thread for the lifetime of the
    // render context.
    let notify = unsafe { &*(ctx as *const RenderNotify) };
    notify.needs_render.store(true, Ordering::Release);
    notify.wake.wake();
}

/// Cheap cloneable handle for controlling a running [`EmbeddedPlayer`].
#[derive(Clone)]
pub struct EmbeddedHandle {
    tx: Sender<EmbeddedCommand>,
    wake: Arc<WakeToken>,
    frame: SharedFrame,
}

impl EmbeddedHandle {
    pub fn send(&self, cmd: EmbeddedCommand) {
        let _ = self.tx.try_send(cmd);
        self.wake.wake();
    }

    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.frame.latest()
    }

    pub fn shared_frame(&self) -> SharedFrame {
        self.frame.clone()
    }
}

/// Running libmpv instance on a dedicated thread.
pub struct EmbeddedPlayer {
    handle: EmbeddedHandle,
}

impl EmbeddedPlayer {
    /// Check whether `libmpv` can be loaded on this machine without initializing a player.
    pub fn check_available() -> Result<(u32, u32), LibMpvError> {
        let lib = LibMpv::load()?;
        Ok(lib.api_version())
    }

    /// Lazily load `libmpv`, start its worker thread, and return a command handle + event stream.
    pub fn start() -> Result<(Self, Receiver<EmbeddedEvent>), LibMpvError> {
        let lib = Arc::new(LibMpv::load()?);
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let frame = SharedFrame::new();

        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<Arc<WakeToken>, LibMpvError>>();
        let thread_frame = frame.clone();
        let thread_lib = lib.clone();

        thread::Builder::new()
            .name("seiton-libmpv".into())
            .spawn(move || {
                run_worker(thread_lib, cmd_rx, ev_tx, thread_frame, init_tx);
            })
            .map_err(|e| LibMpvError::Init(format!("could not spawn player thread: {e}")))?;

        let wake = init_rx
            .recv()
            .map_err(|_| LibMpvError::Init("player thread exited during startup".into()))??;

        let handle = EmbeddedHandle {
            tx: cmd_tx,
            wake,
            frame,
        };
        Ok((Self { handle }, ev_rx))
    }

    pub fn handle(&self) -> EmbeddedHandle {
        self.handle.clone()
    }
}

/// Internal playback state mirror inside the worker thread so we emit the exact same deduplicated
/// [`PlayerEvent`]s as [`crate::mpv::MpvState`].
struct WorkerState {
    path: Option<String>,
    title: Option<String>,
    time_pos: Option<f64>,
    duration: Option<f64>,
    paused: bool,
    idle: bool,
    at_end: bool,
    volume: f64,
    muted: bool,
    video_w: u32,
    video_h: u32,
    render_max_w: u32,
    render_max_h: u32,
    pending_sub_pref: Option<TrackPreference>,
    pending_audio_pref: Option<TrackPreference>,
    frame_seq: u64,
}

impl Default for WorkerState {
    fn default() -> Self {
        Self {
            path: None,
            title: None,
            time_pos: None,
            duration: None,
            paused: false,
            idle: true,
            at_end: false,
            volume: 100.0,
            muted: false,
            video_w: 0,
            video_h: 0,
            render_max_w: 1280,
            render_max_h: 720,
            pending_sub_pref: None,
            pending_audio_pref: None,
            frame_seq: 0,
        }
    }
}

fn run_worker(
    lib: Arc<LibMpv>,
    cmd_rx: Receiver<EmbeddedCommand>,
    ev_tx: Sender<EmbeddedEvent>,
    frame_slot: SharedFrame,
    init_tx: std::sync::mpsc::Sender<Result<Arc<WakeToken>, LibMpvError>>,
) {
    // SAFETY: `mpv_create` allocates a new independent `mpv_handle`.
    let handle = unsafe { (lib.create)() };
    if handle.is_null() {
        let _ = init_tx.send(Err(LibMpvError::Init("mpv_create returned null".into())));
        return;
    }

    // Core options before `mpv_initialize`.
    let options: &[(&str, &str)] = &[
        ("vo", "libmpv"),
        ("hwdec", "no"),
        ("idle", "yes"),
        ("keep-open", "yes"),
        ("osc", "no"),
        ("osd-level", "0"),
        ("input-default-bindings", "no"),
        ("input-vo-keyboard", "no"),
        ("ytdl", "no"),
        ("sub-auto", "fuzzy"),
        ("embeddedfonts", "yes"),
        ("audio-client-name", "Seiton"),
        ("audio-fallback-to-null", "yes"),
        ("network-timeout", "30"),
        (
            "stream-lavf-o",
            "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5",
        ),
        ("terminal", "no"),
    ];
    for &(k, v) in options {
        if let Err(e) = lib.set_option_str(handle, k, v) {
            tracing::debug!("libmpv option {k}={v} ignored: {e}");
        }
    }

    // SAFETY: `handle` was created above and has not yet been initialized.
    let rc = unsafe { (lib.initialize)(handle) };
    if rc < 0 {
        // SAFETY: Clean up the uninitialized handle on error.
        unsafe { (lib.terminate_destroy)(handle) };
        let _ = init_tx.send(Err(LibMpvError::Mpv {
            code: rc,
            context: "mpv_initialize",
        }));
        return;
    }

    // Create software render context (BGRA8 output -> direct GPUI RenderImage).
    let api_type = c"sw";
    let mut render_params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_API_TYPE,
            data: api_type.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];
    let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
    // SAFETY: `handle` is initialized and `render_params` is terminated by `MPV_RENDER_PARAM_INVALID`.
    let rrc = unsafe {
        (lib.render_context_create)(&raw mut render_ctx, handle, render_params.as_mut_ptr())
    };
    if rrc < 0 || render_ctx.is_null() {
        // SAFETY: Destroy handle on render init failure.
        unsafe { (lib.terminate_destroy)(handle) };
        let _ = init_tx.send(Err(LibMpvError::Mpv {
            code: rrc,
            context: "mpv_render_context_create",
        }));
        return;
    }

    // Observe properties feeding PlayerEvent + tracks/chapters/volume/dimensions.
    let observed: &[(u64, &str, c_int)] = &[
        (OBS_PATH, "path", MPV_FORMAT_STRING),
        (OBS_TITLE, "media-title", MPV_FORMAT_STRING),
        (OBS_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE),
        (OBS_DURATION, "duration", MPV_FORMAT_DOUBLE),
        (OBS_PAUSE, "pause", MPV_FORMAT_FLAG),
        (OBS_IDLE, "idle-active", MPV_FORMAT_FLAG),
        (OBS_EOF, "eof-reached", MPV_FORMAT_FLAG),
        (OBS_VOLUME, "volume", MPV_FORMAT_DOUBLE),
        (OBS_MUTE, "mute", MPV_FORMAT_FLAG),
        (OBS_TRACK_COUNT, "track-list/count", MPV_FORMAT_INT64),
        (OBS_CHAPTER_COUNT, "chapter-list/count", MPV_FORMAT_INT64),
        (OBS_DWIDTH, "dwidth", MPV_FORMAT_INT64),
        (OBS_DHEIGHT, "dheight", MPV_FORMAT_INT64),
        (OBS_SID, "sid", MPV_FORMAT_STRING),
        (OBS_AID, "aid", MPV_FORMAT_STRING),
        (OBS_PAUSED_FOR_CACHE, "paused-for-cache", MPV_FORMAT_FLAG),
    ];
    for &(id, name, fmt) in observed {
        let _ = lib.observe(handle, id, name, fmt);
    }

    let wake = Arc::new(WakeToken {
        lib: lib.clone(),
        handle: Mutex::new(Some(handle)),
    });
    let notify = Box::new(RenderNotify {
        needs_render: AtomicBool::new(false),
        wake: wake.clone(),
    });
    let notify_ptr = Box::into_raw(notify);

    // SAFETY: `notify_ptr` remains valid until `mpv_render_context_free` completes below.
    unsafe {
        (lib.render_context_set_update_callback)(
            render_ctx,
            Some(on_render_update),
            notify_ptr.cast(),
        );
    }

    if init_tx.send(Ok(wake.clone())).is_err() {
        cleanup(&lib, handle, render_ctx, &wake, notify_ptr, &frame_slot);
        return;
    }

    let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::Connected));
    let mut state = WorkerState::default();
    let mut running = true;

    while running {
        // 1. Process all pending commands.
        while let Ok(cmd) = cmd_rx.try_recv() {
            if !apply_command(
                &lib,
                handle,
                &mut state,
                cmd,
                &ev_tx,
                &frame_slot,
                &notify_ptr,
            ) {
                running = false;
                break;
            }
        }
        if !running {
            break;
        }

        // 2. Drain all pending libmpv events non-blockingly.
        loop {
            // SAFETY: `handle` is live and owned exclusively by this thread for event polling.
            let ev_ptr = unsafe { (lib.wait_event)(handle, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            // SAFETY: `ev_ptr` is valid until the next `mpv_wait_event` call.
            let ev = unsafe { &*ev_ptr };
            if ev.event_id == MPV_EVENT_NONE {
                break;
            }
            if !handle_mpv_event(&lib, handle, ev, &mut state, &ev_tx) {
                running = false;
                break;
            }
        }
        if !running {
            break;
        }

        // 3. Render a video frame if libmpv signalled an update.
        // SAFETY: `notify_ptr` is live on this thread until cleanup.
        let needs = unsafe { &*notify_ptr }
            .needs_render
            .swap(false, Ordering::AcqRel);
        if needs {
            render_frame(&lib, render_ctx, &mut state, &frame_slot, &ev_tx);
        }

        // 4. Wait briefly for the next event, command wakeup, or frame callback.
        if cmd_rx.is_closed() {
            break;
        }
        // SAFETY: `handle` is live; returns immediately when woken by `mpv_wakeup`.
        let ev_ptr = unsafe { (lib.wait_event)(handle, 0.05) };
        if !ev_ptr.is_null() {
            // SAFETY: `ev_ptr` is valid until the next `mpv_wait_event` call.
            let ev = unsafe { &*ev_ptr };
            if ev.event_id != MPV_EVENT_NONE
                && !handle_mpv_event(&lib, handle, ev, &mut state, &ev_tx)
            {
                break;
            }
        }
    }

    let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::Disconnected));
    cleanup(&lib, handle, render_ctx, &wake, notify_ptr, &frame_slot);
}

fn cleanup(
    lib: &LibMpv,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    wake: &WakeToken,
    notify_ptr: *mut RenderNotify,
    frame_slot: &SharedFrame,
) {
    frame_slot.clear();
    // Prevent any late wakeup call before destroying the handle (blocks until any in-flight
    // `mpv_wakeup` finishes).
    wake.invalidate();
    // SAFETY: Detach callback before freeing the render context.
    unsafe { (lib.render_context_set_update_callback)(render_ctx, None, ptr::null_mut()) };
    // SAFETY: libmpv requires `mpv_render_context_free` BEFORE `mpv_terminate_destroy`.
    unsafe { (lib.render_context_free)(render_ctx) };
    // SAFETY: `handle` is destroyed last and no longer accessed anywhere.
    unsafe { (lib.terminate_destroy)(handle) };
    // SAFETY: `notify_ptr` was created with `Box::into_raw` and is no longer referenced by mpv.
    drop(unsafe { Box::from_raw(notify_ptr) });
}

fn apply_command(
    lib: &LibMpv,
    handle: *mut MpvHandle,
    state: &mut WorkerState,
    cmd: EmbeddedCommand,
    ev_tx: &Sender<EmbeddedEvent>,
    frame_slot: &SharedFrame,
    notify_ptr: &*mut RenderNotify,
) -> bool {
    match cmd {
        EmbeddedCommand::Load {
            path,
            start,
            sub_pref,
            audio_pref,
        } => {
            state.pending_sub_pref = sub_pref;
            state.pending_audio_pref = audio_pref;
            // Reset path & track selections so reloading the same path always fires MediaChanged
            // and "Subtitles off" on one anime never bleeds into the next.
            state.path = None;
            state.at_end = false;
            let _ = lib.set_property_str(handle, "sid", "auto");
            let _ = lib.set_property_str(handle, "aid", "auto");
            let start_str = if start > 0.05 && start.is_finite() {
                format!("{start:.2}")
            } else {
                "none".to_string()
            };
            let _ = lib.set_property_str(handle, "start", &start_str);
            let _ = lib.set_property_flag(handle, "pause", false);
            if let Err(e) = lib.run_command(handle, &["loadfile", &path, "replace"]) {
                let _ = ev_tx.try_send(EmbeddedEvent::Error(e.to_string()));
            }
        }
        EmbeddedCommand::Pause(p) => {
            let _ = lib.set_property_flag(handle, "pause", p);
        }
        EmbeddedCommand::TogglePause => {
            if state.at_end {
                let _ = lib.run_command(handle, &["seek", "0", "absolute+exact"]);
                let _ = lib.set_property_flag(handle, "pause", false);
            } else {
                let _ = lib.set_property_flag(handle, "pause", !state.paused);
            }
        }
        EmbeddedCommand::Seek(secs) if secs.is_finite() => {
            let s = format!("{:.3}", secs.max(0.0));
            let _ = lib.run_command(handle, &["seek", &s, "absolute+exact"]);
        }
        EmbeddedCommand::Seek(_) => {}
        EmbeddedCommand::SeekRelative(delta) if delta.is_finite() => {
            let s = format!("{delta:.3}");
            let _ = lib.run_command(handle, &["seek", &s, "relative"]);
        }
        EmbeddedCommand::SeekRelative(_) => {}
        EmbeddedCommand::SetVolume(vol) if vol.is_finite() => {
            let _ = lib.set_property_f64(handle, "volume", vol.clamp(0.0, 150.0));
        }
        EmbeddedCommand::SetVolume(_) => {}
        EmbeddedCommand::SetMute(m) => {
            let _ = lib.set_property_flag(handle, "mute", m);
        }
        EmbeddedCommand::SetSubTrack(Some(id)) => {
            let _ = lib.set_property_i64(handle, "sid", id);
        }
        EmbeddedCommand::SetSubTrack(None) => {
            let _ = lib.set_property_str(handle, "sid", "no");
        }
        EmbeddedCommand::SetAudioTrack(id) => {
            let _ = lib.set_property_i64(handle, "aid", id);
        }
        EmbeddedCommand::SetRenderSize { width, height } => {
            let w = width.clamp(64, 1920);
            let h = height.clamp(64, 1080);
            if (state.render_max_w, state.render_max_h) != (w, h) {
                state.render_max_w = w;
                state.render_max_h = h;
                // Re-render current frame at the new size (important while paused!).
                // SAFETY: `notify_ptr` is valid for the lifetime of the worker loop.
                unsafe { &**notify_ptr }
                    .needs_render
                    .store(true, Ordering::Release);
            }
        }
        EmbeddedCommand::Stop => {
            let _ = lib.run_command(handle, &["stop"]);
            frame_slot.clear();
        }
        EmbeddedCommand::Quit => return false,
    }
    true
}

fn handle_mpv_event(
    lib: &LibMpv,
    handle: *mut MpvHandle,
    ev: &super::ffi::MpvEvent,
    state: &mut WorkerState,
    ev_tx: &Sender<EmbeddedEvent>,
) -> bool {
    match ev.event_id {
        MPV_EVENT_SHUTDOWN => return false,
        MPV_EVENT_END_FILE => {
            let reason = if !ev.data.is_null() {
                // SAFETY: For `MPV_EVENT_END_FILE`, `ev.data` points to `MpvEventEndFile`.
                let ef = unsafe { &*(ev.data as *const MpvEventEndFile) };
                if ef.reason == MPV_END_FILE_REASON_ERROR {
                    let _ = ev_tx.try_send(EmbeddedEvent::Error(format!(
                        "Could not play file (mpv error {})",
                        ef.error
                    )));
                }
                match ef.reason {
                    MPV_END_FILE_REASON_EOF => Stop::End,
                    MPV_END_FILE_REASON_QUIT => Stop::Quit,
                    _ => Stop::Other,
                }
            } else {
                Stop::Other
            };
            emit_stop(state, reason, ev_tx);
        }
        MPV_EVENT_IDLE => {
            emit_stop(state, Stop::Other, ev_tx);
        }
        MPV_EVENT_FILE_LOADED => {
            let tracks = read_tracks(lib, handle);
            apply_track_prefs(lib, handle, state, &tracks);
            let tracks = read_tracks(lib, handle);
            let _ = ev_tx.try_send(EmbeddedEvent::TracksChanged(tracks));
            let chapters = read_chapters(lib, handle);
            let _ = ev_tx.try_send(EmbeddedEvent::ChaptersChanged(chapters));
        }
        MPV_EVENT_VIDEO_RECONFIG => {
            emit_video_size(state, ev_tx);
        }
        MPV_EVENT_PROPERTY_CHANGE if !ev.data.is_null() => {
            // SAFETY: For `MPV_EVENT_PROPERTY_CHANGE`, `ev.data` points to `MpvEventProperty`.
            let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
            handle_property(lib, handle, ev.reply_userdata, prop, state, ev_tx);
        }
        _ => {}
    }
    true
}

fn handle_property(
    lib: &LibMpv,
    handle: *mut MpvHandle,
    id: u64,
    prop: &MpvEventProperty,
    state: &mut WorkerState,
    ev_tx: &Sender<EmbeddedEvent>,
) {
    match id {
        OBS_PATH => {
            let path = prop_string(prop).filter(|s| !s.is_empty());
            if path != state.path {
                state.path = path;
                state.time_pos = None;
                state.duration = None;
                state.at_end = false;
                if state.path.is_some() {
                    let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::MediaChanged {
                        path: state.path.clone(),
                        title: state.title.clone(),
                    }));
                } else {
                    emit_stop(state, Stop::Other, ev_tx);
                }
            }
        }
        OBS_TITLE => {
            let title = prop_string(prop).filter(|s| !s.is_empty());
            if title != state.title {
                state.title = title;
                if state.path.is_none() && state.title.is_some() && !state.idle {
                    let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::MediaChanged {
                        path: state.path.clone(),
                        title: state.title.clone(),
                    }));
                }
            }
        }
        OBS_TIME_POS => {
            state.time_pos = prop_f64(prop);
            // mpv does not report a property again when it stays the same, so the duration of a
            // file as long as the one before has to be asked for.
            if state.time_pos.is_some() && state.duration.is_none() {
                state.duration = lib
                    .get_property_json(handle, "duration")
                    .and_then(|v| v.as_f64());
            }
            emit_position(state, ev_tx);
        }
        OBS_DURATION => {
            state.duration = prop_f64(prop);
            emit_position(state, ev_tx);
        }
        OBS_PAUSE => {
            if let Some(p) = prop_flag(prop)
                && p != state.paused
            {
                state.paused = p;
                let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::Paused(p)));
            }
        }
        OBS_IDLE => {
            if let Some(idle) = prop_flag(prop) {
                state.idle = idle;
                if idle {
                    emit_stop(state, Stop::Other, ev_tx);
                }
            }
        }
        OBS_EOF => {
            if let Some(eof) = prop_flag(prop)
                && eof != state.at_end
            {
                state.at_end = eof;
                let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::AtEnd(eof)));
            }
        }
        OBS_PAUSED_FOR_CACHE => {
            if let Some(buffering) = prop_flag(prop) {
                let _ = ev_tx.try_send(EmbeddedEvent::Buffering(buffering));
            }
        }
        OBS_VOLUME => {
            if let Some(v) = prop_f64(prop) {
                state.volume = v;
                let _ = ev_tx.try_send(EmbeddedEvent::VolumeChanged {
                    volume: state.volume,
                    muted: state.muted,
                });
            }
        }
        OBS_MUTE => {
            if let Some(m) = prop_flag(prop) {
                state.muted = m;
                let _ = ev_tx.try_send(EmbeddedEvent::VolumeChanged {
                    volume: state.volume,
                    muted: state.muted,
                });
            }
        }
        OBS_TRACK_COUNT | OBS_SID | OBS_AID => {
            let tracks = read_tracks(lib, handle);
            let _ = ev_tx.try_send(EmbeddedEvent::TracksChanged(tracks));
        }
        OBS_CHAPTER_COUNT => {
            let chapters = read_chapters(lib, handle);
            let _ = ev_tx.try_send(EmbeddedEvent::ChaptersChanged(chapters));
        }
        OBS_DWIDTH => {
            if let Some(w) = prop_i64(prop) {
                state.video_w = w.max(0) as u32;
                emit_video_size(state, ev_tx);
            }
        }
        OBS_DHEIGHT => {
            if let Some(h) = prop_i64(prop) {
                state.video_h = h.max(0) as u32;
                emit_video_size(state, ev_tx);
            }
        }
        _ => {}
    }
}

fn emit_position(state: &WorkerState, ev_tx: &Sender<EmbeddedEvent>) {
    if let (Some(t), Some(d)) = (state.time_pos, state.duration)
        && d > 0.0
    {
        let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::Position {
            time_pos: t,
            duration: d,
        }));
    }
}

fn emit_stop(state: &mut WorkerState, how: Stop, ev_tx: &Sender<EmbeddedEvent>) {
    let had = state.path.take().is_some() || state.title.take().is_some();
    state.time_pos = None;
    state.duration = None;
    state.at_end = false;
    if had {
        let _ = ev_tx.try_send(EmbeddedEvent::Player(PlayerEvent::Stopped(how)));
    }
}

fn emit_video_size(state: &WorkerState, ev_tx: &Sender<EmbeddedEvent>) {
    if state.video_w > 0 && state.video_h > 0 {
        let _ = ev_tx.try_send(EmbeddedEvent::VideoSizeChanged {
            width: state.video_w,
            height: state.video_h,
        });
    }
}

fn apply_track_prefs(
    lib: &LibMpv,
    handle: *mut MpvHandle,
    state: &mut WorkerState,
    tracks: &[Track],
) {
    if let Some(pref) = state.pending_sub_pref.take()
        && let Some(choice) = pick_track(tracks, TrackKind::Sub, &pref)
    {
        match choice {
            Some(id) => {
                let _ = lib.set_property_i64(handle, "sid", id);
            }
            None => {
                let _ = lib.set_property_str(handle, "sid", "no");
            }
        }
    }
    if let Some(pref) = state.pending_audio_pref.take()
        && let Some(Some(id)) = pick_track(tracks, TrackKind::Audio, &pref)
    {
        let _ = lib.set_property_i64(handle, "aid", id);
    }
}

fn render_frame(
    lib: &LibMpv,
    render_ctx: *mut MpvRenderContext,
    state: &mut WorkerState,
    frame_slot: &SharedFrame,
    ev_tx: &Sender<EmbeddedEvent>,
) {
    // SAFETY: `render_ctx` is live and owned by this thread.
    let flags = unsafe { (lib.render_context_update)(render_ctx) };
    // Even if `MPV_RENDER_UPDATE_FRAME` isn't set, allow re-rendering after a resize when paused.
    if (flags & MPV_RENDER_UPDATE_FRAME) == 0 && state.video_w == 0 {
        return;
    }
    let (w, h) = fit_frame_size(
        state.video_w,
        state.video_h,
        state.render_max_w,
        state.render_max_h,
    );
    let stride = (w as usize) * 4;
    let mut pixels = vec![0u8; stride * (h as usize)];
    let mut size_param: [c_int; 2] = [w as c_int, h as c_int];
    let mut stride_param: usize = stride;
    let mut block_param: c_int = 0;
    let format = c"bgra";

    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_SIZE,
            data: size_param.as_mut_ptr().cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_FORMAT,
            data: format.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_STRIDE,
            data: (&raw mut stride_param).cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_POINTER,
            data: pixels.as_mut_ptr().cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&raw mut block_param).cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];

    // SAFETY: `pixels` holds `stride * h` bytes matching `size_param` and `stride_param`, and
    // `params` is terminated by `MPV_RENDER_PARAM_INVALID`.
    let rc = unsafe { (lib.render_context_render)(render_ctx, params.as_mut_ptr()) };
    if rc < 0 {
        return;
    }
    state.frame_seq += 1;
    let seq = state.frame_seq;
    frame_slot.store(VideoFrame {
        width: w,
        height: h,
        bytes: Arc::new(pixels),
        seq,
    });
    let _ = ev_tx.try_send(EmbeddedEvent::FrameReady(seq));
}

fn prop_string(prop: &MpvEventProperty) -> Option<String> {
    if prop.format != MPV_FORMAT_STRING || prop.data.is_null() {
        return None;
    }
    // SAFETY: For `MPV_FORMAT_STRING`, `prop.data` is a `char**`.
    let ptr = unsafe { *(prop.data as *const *const c_char) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` points to a NUL-terminated C string valid for this event.
    Some(
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn prop_f64(prop: &MpvEventProperty) -> Option<f64> {
    if prop.format != MPV_FORMAT_DOUBLE || prop.data.is_null() {
        return None;
    }
    // SAFETY: For `MPV_FORMAT_DOUBLE`, `prop.data` points to a `c_double`.
    Some(unsafe { *(prop.data as *const c_double) })
}

fn prop_flag(prop: &MpvEventProperty) -> Option<bool> {
    if prop.format != MPV_FORMAT_FLAG || prop.data.is_null() {
        return None;
    }
    // SAFETY: For `MPV_FORMAT_FLAG`, `prop.data` points to a `c_int`.
    Some(unsafe { *(prop.data as *const c_int) } != 0)
}

fn prop_i64(prop: &MpvEventProperty) -> Option<i64> {
    if prop.format != MPV_FORMAT_INT64 || prop.data.is_null() {
        return None;
    }
    // SAFETY: For `MPV_FORMAT_INT64`, `prop.data` points to an `i64`.
    Some(unsafe { *(prop.data as *const i64) })
}

fn read_tracks(lib: &LibMpv, handle: *mut MpvHandle) -> Vec<Track> {
    let Some(val) = lib.get_property_json(handle, "track-list") else {
        return Vec::new();
    };
    parse_tracks_json(&val)
}

fn read_chapters(lib: &LibMpv, handle: *mut MpvHandle) -> Vec<Chapter> {
    let Some(val) = lib.get_property_json(handle, "chapter-list") else {
        return Vec::new();
    };
    parse_chapters_json(&val)
}

/// Pure JSON -> [`Track`] list parser (shared with unit tests).
pub(crate) fn parse_tracks_json(val: &serde_json::Value) -> Vec<Track> {
    let Some(items) = val.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_i64()?;
            let kind = match item.get("type")?.as_str()? {
                "video" => TrackKind::Video,
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Sub,
                _ => return None,
            };
            Some(Track {
                id,
                kind,
                title: item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                lang: item.get("lang").and_then(|v| v.as_str()).map(str::to_owned),
                codec: item
                    .get("codec")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                selected: item
                    .get("selected")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                default: item
                    .get("default")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                forced: item
                    .get("forced")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                external: item
                    .get("external")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            })
        })
        .collect()
}

/// Pure JSON -> [`Chapter`] list parser (shared with unit tests).
pub(crate) fn parse_chapters_json(val: &serde_json::Value) -> Vec<Chapter> {
    let Some(items) = val.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let time = item.get("time")?.as_f64()?;
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(Chapter { title, time })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_tracks_and_chapters_json() {
        let tracks = parse_tracks_json(&json!([
            {"id": 1, "type": "video", "codec": "hevc", "selected": true},
            {"id": 1, "type": "audio", "lang": "jpn", "title": "Japanese (Original)", "selected": true, "default": true},
            {"id": 2, "type": "audio", "lang": "eng", "title": "English (Dub)", "selected": false},
            {"id": 1, "type": "sub", "lang": "eng", "title": "English (Full ASS)", "selected": true, "external": false}
        ]));
        assert_eq!(tracks.len(), 4);
        assert_eq!(tracks[1].kind, TrackKind::Audio);
        assert_eq!(tracks[1].display_label(), "Japanese (Original)");
        assert!(tracks[3].selected && !tracks[3].external);

        let chapters = parse_chapters_json(&json!([
            {"title": "Opening", "time": 0.0},
            {"title": "Part A", "time": 90.0},
            {"title": "Ending", "time": 1350.0}
        ]));
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[1].title, "Part A");
        assert!((chapters[1].time - 90.0).abs() < 1e-6);
    }
}
