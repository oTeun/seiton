//! The wallpaper under the frosted glass (UI-17). The user's image is copied into the data
//! folder's `wallpaper` directory, decoded off the UI thread, downscaled and blurred to the
//! chosen strength, and painted under the shell glass with a veil of the shell tone. The
//! theme only treats it as present once it has decoded, so a missing or broken file falls
//! back to the plain glass.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Global, IntoElement as _, ObjectFit, ParentElement as _,
    RenderImage, Styled as _, StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use seiton_store::settings::WallpaperSettings;
use seiton_ui::theme::Theme;

/// Longest edge an unblurred wallpaper is decoded at; blur shrinks it further (the GPU's
/// upscale does part of the blurring), so a strong blur costs little memory.
const MAX_EDGE: f32 = 2560.0;

#[derive(Default)]
struct Wallpaper {
    /// The file and blur asked for last.
    wanted: Option<(String, u8)>,
    image: Option<Arc<RenderImage>>,
}

impl Global for Wallpaper {}

/// Whether a wallpaper image is decoded and ready to paint.
pub fn is_loaded(cx: &App) -> bool {
    cx.try_global::<Wallpaper>()
        .is_some_and(|w| w.image.is_some())
}

/// Load, reload (another file or blur) or drop the wallpaper to match `prefs`; the theme
/// is re-applied once the new image has landed.
pub fn sync(prefs: &WallpaperSettings, dir: &Path, cx: &mut App) {
    let want = (!prefs.file.is_empty()).then(|| (prefs.file.clone(), prefs.blur.min(100)));
    let w = cx.default_global::<Wallpaper>();
    if w.wanted == want {
        return;
    }
    w.wanted.clone_from(&want);
    let Some((file, blur)) = want else {
        if let Some(old) = w.image.take() {
            cx.drop_image(old, None);
        }
        cx.defer(crate::appearance::refresh);
        return;
    };
    let path = dir.join(&file);
    let decoding = cx.background_spawn(async move { decode(&path, blur) });
    cx.spawn(async move |cx| {
        let image = decoding.await;
        cx.update(|cx| {
            let w = cx.global_mut::<Wallpaper>();
            if w.wanted.as_ref() != Some(&(file, blur)) {
                return;
            }
            // A broken file keeps the old image off screen too: the setting names it.
            if let Some(old) = std::mem::replace(&mut w.image, image) {
                cx.drop_image(old, None);
            }
            crate::appearance::refresh(cx);
        });
    })
    .detach();
}

/// The wallpaper, its veil and the shell glass, to lay under the shell's content when the
/// theme shows a wallpaper. `radius` rounds them like the window.
pub fn layers(theme: &Theme, radius: f32, cx: &App) -> Option<Vec<AnyElement>> {
    if !theme.shows_wallpaper() {
        return None;
    }
    let image = cx.try_global::<Wallpaper>()?.image.clone()?;
    let layer = || {
        div()
            .absolute()
            .inset_0()
            .when(radius > 0.0, |el| el.rounded(px(radius)))
    };
    Some(vec![
        layer()
            .overflow_hidden()
            .child(
                img(image)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .when(radius > 0.0, |el| el.rounded(px(radius))),
            )
            .into_any_element(),
        layer().bg(theme.wallpaper_veil()).into_any_element(),
        layer().bg(theme.glass()).into_any_element(),
    ])
}

/// Copy `source` into `dir` as the only wallpaper there; returns the new file name. The
/// name is new on every import, so picking another image always reloads.
pub fn import(source: &Path, dir: &Path) -> Result<String, String> {
    image::ImageReader::open(source)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| format!("not an image Seiton can read: {e}"))?;
    clear(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("img")
        .to_ascii_lowercase();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = format!("wallpaper-{stamp}.{ext}");
    std::fs::copy(source, dir.join(&name)).map_err(|e| e.to_string())?;
    Ok(name)
}

/// Delete every wallpaper copy in `dir`.
pub fn clear(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path: PathBuf = entry.path();
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Longest edge to decode at for a blur of `blur` percent.
fn edge_for(blur: u8) -> u32 {
    let b = f32::from(blur.min(100)) / 100.0;
    (MAX_EDGE / (1.0 + b * 15.0)).round() as u32
}

fn decode(path: &Path, blur: u8) -> Option<Arc<RenderImage>> {
    let img = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .ok()?
        .decode()
        .inspect_err(|e| tracing::warn!("wallpaper {} undecodable: {e}", path.display()))
        .ok()?;
    let edge = edge_for(blur);
    let img = if img.width().max(img.height()) > edge {
        img.resize(edge, edge, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let img = if blur > 0 {
        img.fast_blur(1.0 + f32::from(blur.min(100)) / 25.0)
    } else {
        img
    };
    let mut rgba = img.into_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stronger_blur_decodes_smaller() {
        assert_eq!(edge_for(0), 2560);
        assert!(edge_for(40) < edge_for(10));
        assert!(edge_for(100) >= 150 && edge_for(255) == edge_for(100));
    }

    #[test]
    fn import_replaces_the_previous_copy() {
        let dir = std::env::temp_dir().join(format!("seiton-wallpaper-{}", std::process::id()));
        let src = std::env::temp_dir().join(format!("seiton-wall-src-{}.png", std::process::id()));
        image::RgbaImage::new(4, 4).save(&src).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.png"), b"x").unwrap();
        let name = import(&src, &dir).unwrap();
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].file_name().to_string_lossy(), name);
        assert!(decode(&dir.join(&name), 50).is_some());
        let not_image =
            std::env::temp_dir().join(format!("seiton-wall-txt-{}.png", std::process::id()));
        std::fs::write(&not_image, b"hello").unwrap();
        assert!(
            import(&not_image, &dir).is_err(),
            "rejected before touching the old copy"
        );
        assert!(dir.join(&name).exists());
        clear(&dir);
        let _ = std::fs::remove_dir(&dir);
        let _ = std::fs::remove_file(src);
        let _ = std::fs::remove_file(not_image);
    }
}
