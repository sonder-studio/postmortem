use windows::core::{w, HRESULT, HSTRING};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::EventLog::{
    EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender,
    EvtRenderEventXml, EVT_HANDLE,
};
use windows::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;
use windows::Win32::System::IO::DeviceIoControl;

use crate::event::{parse_xml, Event};
use crate::system::System;
use crate::Result;

struct Handle(EVT_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own this handle and close it once.
        unsafe {
            let _ = EvtClose(self.0);
        }
    }
}

// Read newest first, so a flooded log only loses its oldest part.
const MAX_EVENTS: usize = 50_000;

pub struct Scan {
    pub events: Vec<Event>,
    pub unreadable: usize,
}

pub fn scan() -> Result<Scan> {
    let query = w!("*[System[\
        (Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or \
        (Provider[@Name='Microsoft-Windows-WER-SystemErrorReporting'] and EventID=1001) or \
        (Provider[@Name='EventLog'] and EventID=6008) or \
        (Provider[@Name='Microsoft-Windows-WHEA-Logger'] and (Level=1 or Level=2 or Level=3)) or \
        (Provider[@Name='Display'] and EventID=4101) or \
        (Provider[@Name='nvlddmkm'] and (EventID=13 or EventID=14 or EventID=153)) or \
        (Provider[@Name='disk'] and (EventID=7 or EventID=11 or EventID=51 or EventID=153))]]");
    // SAFETY: both strings are static and null-terminated.
    let results = Handle(unsafe {
        EvtQuery(
            None,
            w!("System"),
            query,
            EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
        )?
    });

    let mut scan = Scan {
        events: Vec::new(),
        unreadable: 0,
    };
    loop {
        let mut batch = [0isize; 32];
        let mut count = 0;
        // SAFETY: `batch` and `count` outlive the call.
        match unsafe { EvtNext(results.0, &mut batch, 15_000, 0, &mut count) } {
            Ok(()) => {}
            Err(e) if e.code() == HRESULT::from_win32(ERROR_NO_MORE_ITEMS.0) => return Ok(scan),
            Err(e) => return Err(e.into()),
        }
        let handles: Vec<Handle> = batch[..count as usize]
            .iter()
            .map(|h| Handle(EVT_HANDLE(*h)))
            .collect();
        for h in &handles {
            match render(h).and_then(|xml| parse_xml(&xml)) {
                Ok(Some(e)) => scan.events.push(e),
                Ok(None) => {}
                Err(_) => scan.unreadable += 1,
            }
        }
        if scan.events.len() >= MAX_EVENTS {
            return Ok(scan);
        }
    }
}

fn render(event: &Handle) -> Result<String> {
    let (mut used, mut props) = (0u32, 0u32);
    // SAFETY: a size query with no buffer.
    let sized = unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            0,
            None,
            &mut used,
            &mut props,
        )
    };
    if let Err(e) = sized {
        if e.code() != HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0) {
            return Err(e.into());
        }
    }
    let mut buf = vec![0u16; (used as usize).div_ceil(2)];
    // SAFETY: the buffer holds at least `used` bytes.
    unsafe {
        EvtRender(
            None,
            event.0,
            EvtRenderEventXml.0,
            (buf.len() * 2) as u32,
            Some(buf.as_mut_ptr().cast()),
            &mut used,
            &mut props,
        )?;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Ok(String::from_utf16(&buf[..end])?)
}

pub fn dumps_enabled() -> Option<bool> {
    reg_u32(
        r"SYSTEM\CurrentControlSet\Control\CrashControl",
        "CrashDumpEnabled",
    )
    .map(|v| v != 0)
}

fn reg_u32(key: &str, value: &str) -> Option<u32> {
    let mut out = 0u32;
    let mut size = 4u32;
    // SAFETY: the output buffer is a u32 and `size` says so.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut out as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(out)
}

fn reg_text(key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `size` is the buffer's size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0)?;
    let text = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub fn system() -> System {
    const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    const BIOS: &str = r"HARDWARE\DESCRIPTION\System\BIOS";
    const GPU: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    let build: Option<u32> = reg_text(NT, "CurrentBuild").and_then(|b| b.parse().ok());
    let windows = build.map(|b| {
        // The registry still says "Windows 10" on Windows 11.
        let name = if b >= 22000 {
            "Windows 11"
        } else {
            "Windows 10 or older"
        };
        let version = reg_text(NT, "DisplayVersion").unwrap_or_default();
        let patch = reg_u32(NT, "UBR").unwrap_or(0);
        format!("{name} {version} (build {b}.{patch})")
    });
    let pair = |a: Option<String>, b: Option<String>| match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    };
    let mut kilobytes = 0u64;
    // SAFETY: the pointer is valid for the call.
    let installed = unsafe { GetPhysicallyInstalledSystemMemory(&mut kilobytes) };

    let mut graphics: Vec<String> = (0..16)
        .filter_map(|n| {
            let key = format!(r"{GPU}\{n:04}");
            let name = reg_text(&key, "DriverDesc")?;
            let version = reg_text(&key, "DriverVersion").unwrap_or_else(|| "unknown".into());
            Some(format!("{name}, driver {version}"))
        })
        .collect();
    graphics.sort();
    graphics.dedup();

    System {
        windows,
        processor: reg_text(
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        ),
        board: pair(
            reg_text(BIOS, "BaseBoardManufacturer"),
            reg_text(BIOS, "BaseBoardProduct"),
        ),
        bios: pair(
            reg_text(BIOS, "BIOSVersion"),
            reg_text(BIOS, "BIOSReleaseDate"),
        ),
        memory_gb: installed.is_ok().then_some(kilobytes / 1024 / 1024),
        graphics,
    }
}

// Opened without read or write access, so no admin is needed.
pub fn system_disk() -> Option<u32> {
    let drive = std::env::var("SystemDrive").ok()?;
    let mut out = STORAGE_DEVICE_NUMBER::default();
    let mut returned = 0u32;
    // SAFETY: the path outlives the call and the handle is closed once.
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(format!(r"\\.\{drive}")),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let result = DeviceIoControl(
            handle,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut out as *mut STORAGE_DEVICE_NUMBER).cast()),
            std::mem::size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(&mut returned),
            None,
        );
        let _ = CloseHandle(handle);
        result.ok()?;
    }
    Some(out.DeviceNumber)
}
