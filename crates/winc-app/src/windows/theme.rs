//! 读取系统的深浅色外观。

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use winit::window::Theme;

/// 读取注册表中应用的深浅色设置（`AppsUseLightTheme`，0 为深色，其余为浅色）。值不存在或读取
/// 失败时返回 `None`。
///
/// 进程运行期间 uxtheme 对该设置的查询结果不随系统切换而更新，直接读注册表总能得到最新值。
#[allow(unsafe_code)] // RegGetValueW
pub fn system_theme() -> Option<Theme> {
    let mut light: u32 = 0;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: 路径与值名都以 NUL 结尾，`RRF_RT_REG_DWORD` 向 `pvdata` 写入一个 `u32`，`light`
    // 与 `bytes` 描述同一个缓冲区，在调用期间有效。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            windows_sys::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut light).cast(),
            &mut bytes,
        )
    };
    let theme = if light == 0 {
        Theme::Dark
    } else {
        Theme::Light
    };
    (status == ERROR_SUCCESS).then_some(theme)
}
