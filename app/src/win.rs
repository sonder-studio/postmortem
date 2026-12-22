use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, HANDLE, HWND, MAX_PATH,
    WAIT_OBJECT_0,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{
    RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD,
    RRF_RT_REG_DWORD,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateMutexW, GetExitCodeProcess, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, ShellExecuteW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MessageBoxW, SetForegroundWindow, ShowWindow, SystemParametersInfoW, MB_ICONERROR,
    SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

pub const TURN_ON_DUMPS: &str = "--turn-on-crash-dumps";
const SMALL_DUMP: u32 = 3;
const DOCS: &str = "https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/";
const CLIPBOARD_TEXT: u32 = 13;

pub fn lock_down_libraries() {
    // SAFETY: takes a flag and touches no memory of ours.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

pub fn first_copy() -> bool {
    // SAFETY: static strings; the mutex lives as long as the process.
    unsafe {
        let made = CreateMutexW(None, false, w!("Local\\PostmortemApp"));
        if made.is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        if let Ok(window) = FindWindowW(PCWSTR::null(), w!("Postmortem")) {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
        false
    }
}

pub fn round_corners(hwnd: isize) {
    let round = DWMWCP_ROUND;
    // SAFETY: the pointer and size describe `round`. Windows 10 refuses, which is fine.
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as _),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        )
    };
}

pub fn animations_on() -> bool {
    let mut on = BOOL(1);
    // SAFETY: Windows writes one BOOL into `on`.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    on.as_bool()
}

pub fn prefers_dark() -> bool {
    let (mut light, mut size) = (0u32, 4u32);
    // SAFETY: the output buffer is a u32 and `size` says so.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    status.is_err() || light == 0
}

pub fn copy(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the block is sized for `wide`, and the clipboard owns it after.
    unsafe {
        OpenClipboard(None).map_err(|e| e.message())?;
        let result = (|| {
            EmptyClipboard()?;
            let block = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let to = GlobalLock(block).cast::<u16>();
            if to.is_null() {
                return Err(windows::core::Error::from_win32());
            }
            to.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
            let _ = GlobalUnlock(block);
            SetClipboardData(CLIPBOARD_TEXT, Some(HANDLE(block.0)))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        result.map_err(|e| e.message())
    }
}

fn open(target: &str) -> Result<(), String> {
    // SAFETY: both strings outlive the call.
    let code = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // Documented: anything above 32 means it worked.
    if code.0 as usize > 32 {
        Ok(())
    } else {
        Err("Windows couldn't open that.".into())
    }
}

pub fn open_docs(url: &str) -> Result<(), String> {
    if !allowed(url) {
        return Err("That isn't one of Microsoft's stop code pages.".into());
    }
    open(url)
}

pub fn open_author() -> Result<(), String> {
    open("https://github.com/kua8")
}

fn allowed(url: &str) -> bool {
    url.strip_prefix(DOCS).is_some_and(|page| {
        !page.is_empty() && page.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub fn system_folder() -> Result<String, String> {
    let mut buffer = [0u16; MAX_PATH as usize];
    // SAFETY: the buffer's length is part of the slice.
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    let dir = buffer
        .get(..len)
        .filter(|d| !d.is_empty())
        .ok_or("Windows folder not found.")?;
    Ok(String::from_utf16_lossy(dir))
}

pub fn open_memory_test() -> Result<(), String> {
    open(&format!(r"{}\MdSched.exe", system_folder()?))
}

pub fn wait_for(process: u32) {
    // SAFETY: the handle is closed once.
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(handle, 10_000);
            let _ = CloseHandle(handle);
        }
    }
}

pub fn ask_to_turn_on_dumps(owner: isize) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = HSTRING::from(exe.as_os_str());
    let args = HSTRING::from(TURN_ON_DUMPS);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: HWND(owner as _),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: every pointer outlives the call and the handle is closed once.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Err(e) = ShellExecuteExW(&mut info) {
            return Err(if e.code() == ERROR_CANCELLED.to_hresult() {
                "You didn't give permission, so nothing was changed.".into()
            } else {
                format!("Nothing was changed. {}", e.message())
            });
        }
        let mut code = 1;
        let finished = WaitForSingleObject(info.hProcess, 30_000) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code).is_ok();
        let _ = CloseHandle(info.hProcess);
        if finished && code == 0 {
            Ok(())
        } else {
            Err("Windows didn't accept the change.".into())
        }
    }
}

pub fn turn_on_dumps() -> bool {
    // SAFETY: the data pointer and size describe SMALL_DUMP.
    unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\CrashControl"),
            w!("CrashDumpEnabled"),
            REG_DWORD.0,
            Some((&SMALL_DUMP as *const u32).cast()),
            4,
        )
    }
    .is_ok()
}

pub fn fatal(message: &str) {
    // SAFETY: both strings outlive the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Postmortem"),
            MB_ICONERROR,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_microsofts_stop_code_pages_open() {
        assert!(knowledge::all()
            .iter()
            .filter_map(|c| c.docs.as_deref())
            .all(allowed));
        for bad in [
            DOCS,
            "https://example.com/",
            "calc.exe",
            "https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/../../x",
            "https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/a?b=c",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}
