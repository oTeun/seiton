//! OS accessibility preferences (UI-19).

/// Whether the OS asks apps to reduce motion. Windows: "Show animations in Windows"
/// (Settings > Accessibility > Visual effects, `SPI_GETCLIENTAREAANIMATION`). Other
/// platforms report no preference for now.
#[cfg(windows)]
pub fn system_reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled: i32 = 1;
    // SAFETY: the out pointer is a valid BOOL for the duration of the call.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    ok != 0 && enabled == 0
}

#[cfg(not(windows))]
pub fn system_reduces_motion() -> bool {
    false
}
