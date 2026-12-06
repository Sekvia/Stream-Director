//! Capturing individual desktop windows (e.g. one browser window per protest stream).
//! Uses Windows' own capture; on other systems these functions report "not supported".

use serde::Serialize;

#[derive(Serialize, Clone, Debug)]
pub struct WindowInfo {
    pub title: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
}

#[cfg(windows)]
mod imp {
    use super::WindowInfo;
    use anyhow::anyhow;

    fn visible_windows() -> anyhow::Result<Vec<xcap::Window>> {
        Ok(xcap::Window::all()?
            .into_iter()
            .filter(|w| !w.is_minimized().unwrap_or(true))
            .filter(|w| w.width().unwrap_or(0) > 120 && w.height().unwrap_or(0) > 80)
            .filter(|w| w.title().map(|t| !t.trim().is_empty()).unwrap_or(false))
            .collect())
    }

    pub fn list_windows() -> anyhow::Result<Vec<WindowInfo>> {
        Ok(visible_windows()?
            .iter()
            .map(|w| WindowInfo {
                title: w.title().unwrap_or_default(),
                app: w.app_name().unwrap_or_default(),
                width: w.width().unwrap_or(0),
                height: w.height().unwrap_or(0),
            })
            .collect())
    }

    pub fn capture(title_contains: &str) -> anyhow::Result<image::DynamicImage> {
        let needle = title_contains.trim().to_lowercase();
        if needle.is_empty() {
            return Err(anyhow!("no window title set"));
        }
        let w = visible_windows()?
            .into_iter()
            .find(|w| {
                w.title()
                    .map(|t| t.to_lowercase().contains(&needle))
                    .unwrap_or(false)
            })
            .ok_or_else(|| anyhow!("no open window matches \"{title_contains}\""))?;
        Ok(image::DynamicImage::ImageRgba8(w.capture_image()?))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::WindowInfo;

    pub fn list_windows() -> anyhow::Result<Vec<WindowInfo>> {
        Ok(Vec::new())
    }

    pub fn capture(_title_contains: &str) -> anyhow::Result<image::DynamicImage> {
        Err(anyhow::anyhow!(
            "window capture is only supported on Windows"
        ))
    }
}

pub use imp::{capture, list_windows};
