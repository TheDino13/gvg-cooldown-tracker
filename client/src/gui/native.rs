//! Минимальные Win32-настройки собственных окон оверлея.
//! Никаких инъекций, хуков, чтения памяти или обращения к процессу игры.

use anyhow::Result;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorGeometry {
    /// Рабочая область монитора в логических пунктах egui.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub pixels_per_point: f32,
}

impl MonitorGeometry {
    pub fn ui_scale(&self) -> f32 {
        (self.height / 1080.0).clamp(0.70, 1.50)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowStatus {
    Applied,
    NotFound,
    #[allow(dead_code)] // Конструируется только в not(windows) ветке.
    Unsupported,
}

#[cfg(windows)]
fn find_owned_window(title: &str) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};

    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0_u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid == std::process::id()).then_some(hwnd)
    }
}

#[cfg(windows)]
unsafe fn geometry_from_monitor(
    monitor: windows_sys::Win32::Graphics::Gdi::HMONITOR,
    hwnd: Option<windows_sys::Win32::Foundation::HWND>,
) -> Option<MonitorGeometry> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};

    if monitor.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..std::mem::zeroed()
    };
    if GetMonitorInfoW(monitor, &mut info) == 0 {
        return None;
    }
    let dpi = match hwnd {
        Some(hwnd) => GetDpiForWindow(hwnd),
        None => GetDpiForSystem(),
    };
    let scale = (dpi as f32 / 96.0).max(0.5);
    let rect = info.rcWork;
    Some(MonitorGeometry {
        x: rect.left as f32 / scale,
        y: rect.top as f32 / scale,
        width: (rect.right - rect.left) as f32 / scale,
        height: (rect.bottom - rect.top) as f32 / scale,
        pixels_per_point: scale,
    })
}

#[cfg(windows)]
pub fn primary_monitor() -> MonitorGeometry {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};

    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        geometry_from_monitor(monitor, None).unwrap_or_else(fallback_monitor)
    }
}

#[cfg(windows)]
pub fn monitor_for_window(title: &str) -> Option<MonitorGeometry> {
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};

    let hwnd = find_owned_window(title)?;
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        geometry_from_monitor(monitor, Some(hwnd))
    }
}

#[cfg(not(windows))]
pub fn primary_monitor() -> MonitorGeometry {
    fallback_monitor()
}

#[cfg(not(windows))]
pub fn monitor_for_window(_title: &str) -> Option<MonitorGeometry> {
    None
}

fn fallback_monitor() -> MonitorGeometry {
    MonitorGeometry {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
        pixels_per_point: 1.0,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn opacity_alpha(opacity: f32) -> u8 {
    let opacity = if opacity.is_finite() {
        opacity.clamp(
            crate::config::MIN_OVERLAY_OPACITY,
            crate::config::MAX_OVERLAY_OPACITY,
        )
    } else {
        crate::config::DEFAULT_OVERLAY_OPACITY
    };
    (opacity * 255.0).round() as u8
}

#[cfg(windows)]
pub fn configure(title: &str, opacity: f32) -> Result<WindowStatus> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongW,
        GWL_EXSTYLE, LWA_ALPHA, LWA_COLORKEY, WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED,
    };

    let Some(hwnd) = find_owned_window(title) else {
        return Ok(WindowStatus::NotFound);
    };
    unsafe {
        // Чёрный (0x000000) цвет viewport становится прозрачным. Постоянный alpha
        // делает тёмные чипы полупрозрачными; цветовые пиксели текста остаются читаемыми.
        let exstyle = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if exstyle & WS_EX_LAYERED as i32 == 0 {
            SetWindowLongW(hwnd, GWL_EXSTYLE, exstyle | WS_EX_LAYERED as i32);
        }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) & WS_EX_LAYERED as i32 == 0 {
            anyhow::bail!(
                "не удалось установить WS_EX_LAYERED, ошибка Win32 {}",
                GetLastError()
            );
        }
        if SetLayeredWindowAttributes(
            hwnd,
            0,
            opacity_alpha(opacity),
            LWA_COLORKEY | LWA_ALPHA,
        ) == 0
        {
            anyhow::bail!(
                "SetLayeredWindowAttributes(LWA_COLORKEY|LWA_ALPHA) вернул ошибку Win32 {}",
                GetLastError()
            );
        }
        if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
            anyhow::bail!(
                "SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) вернул ошибку Win32 {}",
                GetLastError()
            );
        }
    }
    Ok(WindowStatus::Applied)
}

#[cfg(windows)]
pub fn primary_button_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 }
}

#[cfg(not(windows))]
pub fn primary_button_down() -> bool {
    false
}

#[cfg(not(windows))]
pub fn configure(_title: &str, _opacity: f32) -> Result<WindowStatus> {
    Ok(WindowStatus::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::opacity_alpha;

    #[test]
    fn overlay_opacity_maps_to_layered_window_alpha() {
        assert_eq!(opacity_alpha(0.20), 51);
        assert_eq!(opacity_alpha(0.90), 230);
        assert_eq!(opacity_alpha(1.0), 255);
        assert_eq!(opacity_alpha(0.0), 51);
        assert_eq!(opacity_alpha(2.0), 255);
        assert_eq!(opacity_alpha(f32::NAN), 230);
    }
}
