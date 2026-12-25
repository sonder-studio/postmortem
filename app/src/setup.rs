use std::path::{Path, PathBuf};

use windows::core::{w, Interface, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath,
    ShellLink, KF_FLAG_DEFAULT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};

pub const UNINSTALL: &str = "--uninstall";
const EXE: &str = "Postmortem.exe";
const LINK: &str = "Postmortem.lnk";

pub struct Place {
    app: PathBuf,
    data: PathBuf,
    menu: PathBuf,
    desktop: PathBuf,
    key: String,
}

fn folder(id: &GUID) -> Result<PathBuf, String> {
    // SAFETY: Windows allocates the string and we free it once.
    unsafe {
        let raw =
            SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.message().to_string())?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        path.map(PathBuf::from).map_err(|e| e.to_string())
    }
}

impl Place {
    pub fn real() -> Result<Self, String> {
        let local = folder(&FOLDERID_LocalAppData)?;
        Ok(Self {
            app: local.join("Programs").join("Postmortem"),
            data: local.join("Postmortem"),
            menu: folder(&FOLDERID_Programs)?,
            desktop: folder(&FOLDERID_Desktop)?,
            key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Postmortem".into(),
        })
    }

    pub fn exe(&self) -> PathBuf {
        self.app.join(EXE)
    }

    // An updated app keeps running from its old file, which now has another name.
    fn ours(&self, path: &Path) -> bool {
        let exe = self.exe();
        path == exe || path == exe.with_extension("old")
    }

    pub fn installed(&self) -> Option<String> {
        self.exe().exists().then(|| self.value("DisplayVersion"))?
    }

    pub fn on_desktop(&self) -> bool {
        self.desktop.join(LINK).exists()
    }

    fn value(&self, name: &str) -> Option<String> {
        let mut text = [0u16; 128];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the buffer and its size in bytes match.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(&self.key),
                &HSTRING::from(name),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        }
        .ok()
        .ok()?;
        let len = text.iter().position(|c| *c == 0)?;
        Some(String::from_utf16_lossy(&text[..len]))
    }

    fn set(&self, name: &str, kind: u32, data: &[u8]) -> Result<(), String> {
        // SAFETY: the data pointer and length come from one slice.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(&self.key),
                &HSTRING::from(name),
                kind,
                Some(data.as_ptr().cast()),
                data.len() as u32,
            )
        }
        .ok()
        .map_err(|e| format!("Couldn't add it to Installed apps. {}", e.message()))
    }

    fn set_text(&self, name: &str, text: &str) -> Result<(), String> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        self.set(name, REG_SZ.0, &bytes)
    }

    fn register(&self, version: &str, size: usize) -> Result<(), String> {
        let exe = self.exe();
        let exe = exe.display();
        for (name, text) in [
            ("DisplayName", "Postmortem"),
            ("DisplayVersion", version),
            ("Publisher", "kua8"),
            (
                "URLInfoAbout",
                "https://github.com/sonder-studio/postmortem",
            ),
            ("InstallLocation", &self.app.display().to_string()),
            ("DisplayIcon", &exe.to_string()),
            ("UninstallString", &format!("\"{exe}\" {UNINSTALL}")),
        ] {
            self.set_text(name, text)?;
        }
        for (name, n) in [
            ("EstimatedSize", (size / 1024) as u32),
            ("NoModify", 1),
            ("NoRepair", 1),
        ] {
            self.set(name, REG_DWORD.0, &n.to_le_bytes())?;
        }
        Ok(())
    }

    // An update changes the exe, so Installed apps has to hear about it.
    pub fn refresh(&self, version: &str) {
        let ours = std::env::current_exe().is_ok_and(|e| e == self.exe());
        if ours && self.value("DisplayVersion").is_some_and(|v| v != version) {
            let _ = self.set_text("DisplayVersion", version);
        }
    }

    pub fn install(&self, exe: &[u8], version: &str, desktop: bool) -> Result<(), String> {
        std::fs::create_dir_all(&self.app)
            .map_err(|e| format!("Couldn't create {}. {e}", self.app.display()))?;
        update::replace(&self.exe(), exe)?;
        shortcut(&self.menu.join(LINK), &self.exe())?;
        if desktop {
            shortcut(&self.desktop.join(LINK), &self.exe())?;
        } else {
            let _ = std::fs::remove_file(self.desktop.join(LINK));
        }
        self.register(version, exe.len())
    }

    // Only ever deletes files Postmortem made, by name.
    pub fn uninstall(&self, forget: bool) -> Result<Option<PathBuf>, String> {
        let exe = self.exe();
        let mut leftover = None;
        if exe.exists() && std::fs::remove_file(&exe).is_err() {
            let away = move_away(&exe, &std::env::temp_dir())
                .map_err(|e| format!("Couldn't remove {}. {e}", exe.display()))?;
            leftover = Some(away);
        }
        update::tidy(&exe);
        let _ = std::fs::remove_dir(&self.app);
        for dir in [&self.menu, &self.desktop] {
            let _ = std::fs::remove_file(dir.join(LINK));
        }
        // SAFETY: a static hive and a string that outlives the call.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.key)) };
        if forget {
            for name in [
                "history.db",
                "history.db-journal",
                "history.db-wal",
                "history.db-shm",
            ] {
                match std::fs::remove_file(self.data.join(name)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(format!(
                            "The app is gone, but {name} couldn't be deleted. {e}"
                        ));
                    }
                    _ => {}
                }
            }
            let copies = std::fs::read_dir(&self.data).into_iter().flatten();
            for copy in copies.flatten().filter(|c| damaged_copy(&c.file_name())) {
                std::fs::remove_file(copy.path()).map_err(|e| {
                    format!("The app is gone, but a damaged copy of your history couldn't be deleted. {e}")
                })?;
            }
            let _ = std::fs::remove_dir(&self.data);
        }
        Ok(leftover)
    }

    pub fn close_running(&self) {
        let mut window = None;
        let mut asked = Vec::new();
        // SAFETY: only window and process handles from Windows, each closed once.
        unsafe {
            while let Ok(found) = FindWindowExW(None, window, PCWSTR::null(), w!("Postmortem")) {
                window = Some(found);
                let mut id = 0;
                GetWindowThreadProcessId(found, Some(&mut id));
                let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
                let Ok(process) = OpenProcess(rights, false, id) else {
                    continue;
                };
                let mut path = [0u16; 1024];
                let mut len = path.len() as u32;
                let named = QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    PWSTR(path.as_mut_ptr()),
                    &mut len,
                );
                let path = PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
                if named.is_ok() && self.ours(&path) && id != std::process::id() {
                    let _ = PostMessageW(Some(HWND(found.0)), WM_CLOSE, WPARAM(0), LPARAM(0));
                    asked.push(process);
                } else {
                    let _ = CloseHandle(process);
                }
            }
            for process in asked {
                WaitForSingleObject(process, 5_000);
                let _ = CloseHandle(process);
            }
        }
    }
}

fn damaged_copy(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("history.damaged-") && name.ends_with(".db")
}

// A running exe can only be renamed within its own drive, and the temp folder may be on another.
fn move_away(exe: &Path, temp: &Path) -> std::io::Result<PathBuf> {
    let name = format!("Postmortem-{}.old", std::process::id());
    let away = temp.join(&name);
    if std::fs::rename(exe, &away).is_ok() {
        return Ok(away);
    }
    let away = exe
        .parent()
        .and_then(Path::parent)
        .unwrap_or(temp)
        .join(name);
    std::fs::rename(exe, &away).map(|()| away)
}

fn shortcut(link: &Path, target: &Path) -> Result<(), String> {
    // SAFETY: COM objects are reference counted, and every string outlives its call.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let make = || -> windows::core::Result<()> {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell.SetPath(&HSTRING::from(target))?;
            shell.SetDescription(w!("Find out why your PC crashed"))?;
            if let Some(dir) = target.parent() {
                shell.SetWorkingDirectory(&HSTRING::from(dir))?;
            }
            shell
                .cast::<IPersistFile>()?
                .Save(&HSTRING::from(link), true)
        };
        make().map_err(|e| format!("Couldn't make a shortcut. {}", e.message()))
    }
}

// A running exe can't delete itself, so Windows does it a moment later.
pub fn sweep(leftover: &Path) {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let Ok(system) = crate::win::system_folder() else {
        return;
    };
    let _ = std::process::Command::new(format!(r"{system}\cmd.exe"))
        .raw_arg(r#"/d /c ping -n 4 127.0.0.1 >nul & del /f /q "%POSTMORTEM_OLD%""#)
        .env("POSTMORTEM_OLD", leftover)
        .current_dir(system)
        .creation_flags(NO_WINDOW)
        .spawn();
}

pub fn wanted(exe: &Path) -> bool {
    exe.file_stem().is_some_and(|s| {
        s.to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("postmortem-setup")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trial(name: &str) -> (Place, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("postmortem-setup-{name}-{}", std::process::id()));
        let place = Place {
            app: root.join("app"),
            data: root.join("data"),
            menu: root.join("menu"),
            desktop: root.join("desk"),
            key: format!(r"Software\PostmortemTest-{name}-{}", std::process::id()),
        };
        for dir in [&place.data, &place.menu, &place.desktop] {
            std::fs::create_dir_all(dir).unwrap();
        }
        (place, root)
    }

    #[test]
    fn installing_twice_then_uninstalling_leaves_only_your_history() {
        let (place, root) = trial("keep");
        std::fs::write(place.data.join("history.db"), "kept").unwrap();
        assert_eq!(place.installed(), None);
        place.install(b"one", "1.0.0", true).unwrap();
        assert!(place.on_desktop() && place.menu.join(LINK).exists());
        place.install(b"two", "1.0.1", false).unwrap();
        assert_eq!(std::fs::read(place.exe()).unwrap(), b"two");
        assert_eq!(place.installed().as_deref(), Some("1.0.1"));
        assert!(!place.on_desktop());
        assert_eq!(place.uninstall(false).unwrap(), None);
        assert!(!place.app.exists() && !place.menu.join(LINK).exists());
        assert_eq!(place.value("DisplayName"), None);
        assert_eq!(
            std::fs::read(place.data.join("history.db")).unwrap(),
            b"kept"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uninstalling_never_deletes_files_it_did_not_make() {
        let (place, root) = trial("forget");
        place.install(b"one", "1.0.0", true).unwrap();
        std::fs::write(place.app.join("notes.txt"), "mine").unwrap();
        std::fs::write(place.data.join("history.db"), "gone").unwrap();
        std::fs::write(
            place.data.join("history.damaged-20260101-000000000.db"),
            "gone",
        )
        .unwrap();
        std::fs::write(place.data.join("photo.jpg"), "mine").unwrap();
        place.uninstall(true).unwrap();
        assert!(!place.exe().exists() && !place.data.join("history.db").exists());
        assert_eq!(std::fs::read_dir(&place.data).unwrap().count(), 1);
        assert!(place.app.join("notes.txt").exists() && place.data.join("photo.jpg").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_exe_that_cannot_reach_the_temp_folder_still_moves() {
        let (place, root) = trial("away");
        place.install(b"one", "1.0.0", false).unwrap();
        let away = move_away(&place.exe(), &root.join("missing")).unwrap();
        assert!(!place.exe().exists() && away.parent() == Some(root.as_path()));
        assert_eq!(std::fs::read(&away).unwrap(), b"one");
        place.uninstall(true).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_updated_app_that_still_runs_is_found() {
        let (place, root) = trial("ours");
        assert!(place.ours(&place.exe()) && place.ours(&place.app.join("Postmortem.old")));
        assert!(!place.ours(&root.join("Postmortem.exe")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_the_setup_file_opens_the_installer() {
        for yes in ["Postmortem-Setup-0.1.0.exe", "postmortem-setup (1).exe"] {
            assert!(wanted(Path::new(yes)), "{yes}");
        }
        for no in ["Postmortem.exe", "Postmortem (1).exe", "setup.exe"] {
            assert!(!wanted(Path::new(no)), "{no}");
        }
    }
}
