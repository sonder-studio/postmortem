use std::ffi::c_void;
use std::ptr::null;

use windows::core::{w, Error, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

use crate::Result;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            return Err(offline(Error::from_win32()));
        }
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened once by `new` and closed once here.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn offline(_: Error) -> String {
    "Couldn't reach GitHub.".into()
}

// The only place Postmortem uses the internet: a plain HTTPS GET to github.com.
pub fn fetch(path: &str, most: usize) -> Result<Vec<u8>> {
    // SAFETY: every handle outlives its use, and each buffer is passed with its size.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Postmortem"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000).map_err(offline)?;
        let host = Handle::new(WinHttpConnect(session.0, w!("github.com"), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            host.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(offline)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(offline)?;

        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(offline)?;
        if status != 200 {
            return Err(format!("GitHub answered with an error ({status})."));
        }

        let mut all = Vec::new();
        let mut part = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0;
            WinHttpReadData(
                request.0,
                part.as_mut_ptr().cast(),
                part.len() as u32,
                &mut got,
            )
            .map_err(offline)?;
            if got == 0 {
                return Ok(all);
            }
            if all.len() + got as usize > most {
                return Err("The download was larger than expected, so it was stopped.".into());
            }
            all.extend_from_slice(&part[..got as usize]);
        }
    }
}
