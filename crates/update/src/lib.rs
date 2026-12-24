mod web;

use std::path::{Path, PathBuf};

use ed25519_compact::{PublicKey, SecretKey, Signature};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

pub use web::fetch;

pub type Result<T> = std::result::Result<T, String>;
pub type Version = [u32; 3];

pub const KEY: &str = include_str!("../release.pub");
pub const NOTE: &str = "update.txt";
const REPO: &str = "/sonder-studio/postmortem/releases";
const MOST: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    hash: String,
    size: usize,
}

pub fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.').map(|p| {
        (p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse().ok())
            .flatten()
    });
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

pub fn name(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

pub fn running() -> Version {
    version(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|n| u8::from_str_radix(&text[n..n + 2], 16).ok())
        .collect()
}

fn sha256(bytes: &[u8]) -> Result<String> {
    let mut out = [0u8; 32];
    // SAFETY: both buffers carry their own lengths.
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut out) }
        .ok()
        .map_err(|e| e.message())?;
    Ok(hex(&out))
}

pub fn describe(version: Version, exe: &[u8], secret: &[u8]) -> Result<String> {
    let secret = SecretKey::from_slice(secret).map_err(|_| "That isn't a signing key.")?;
    let line = format!(
        "postmortem {} {} {}",
        name(version),
        sha256(exe)?,
        exe.len()
    );
    let signature = secret.sign(line.as_bytes(), None);
    Ok(format!("{line}\n{}\n", hex(&signature[..])))
}

// Nothing in the note is believed until its signature checks out.
pub fn read(note: &[u8], key: &str) -> Result<Release> {
    let bad = || "The update isn't signed by Postmortem, so it was ignored.".to_string();
    let note = std::str::from_utf8(note).map_err(|_| bad())?;
    let mut lines = note.lines();
    let (line, signature) = (lines.next().ok_or_else(bad)?, lines.next().ok_or_else(bad)?);
    let key = PublicKey::from_slice(&unhex(key).ok_or_else(bad)?).map_err(|_| bad())?;
    let signature = Signature::from_slice(&unhex(signature).ok_or_else(bad)?).map_err(|_| bad())?;
    key.verify(line.as_bytes(), &signature).map_err(|_| bad())?;
    let parts: Vec<&str> = line.split(' ').collect();
    let ["postmortem", version_text, hash, size] = parts[..] else {
        return Err(bad());
    };
    Ok(Release {
        version: version(version_text).ok_or_else(bad)?,
        hash: hash.into(),
        size: size.parse().ok().filter(|s| *s <= MOST).ok_or_else(bad)?,
    })
}

pub fn newer(get: impl Fn(&str, usize) -> Result<Vec<u8>>, key: &str) -> Result<Option<Release>> {
    let note = get(&format!("{REPO}/latest/download/{NOTE}"), 4096)?;
    let release = read(&note, key)?;
    Ok((release.version > running()).then_some(release))
}

pub fn download(
    get: impl Fn(&str, usize) -> Result<Vec<u8>>,
    release: &Release,
) -> Result<Vec<u8>> {
    let path = format!("{REPO}/download/v{}/Postmortem.exe", name(release.version));
    let exe = get(&path, release.size)?;
    if exe.len() != release.size || sha256(&exe)? != release.hash {
        return Err("The download was damaged, so nothing was changed.".into());
    }
    Ok(exe)
}

fn beside(exe: &Path) -> (PathBuf, PathBuf) {
    (exe.with_extension("new"), exe.with_extension("old"))
}

// Windows won't overwrite a running exe, but it will let it be renamed.
pub fn replace(exe: &Path, bytes: &[u8]) -> Result<()> {
    let (new, old) = beside(exe);
    let result = (|| {
        let mut file = std::fs::File::create(&new)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        if !exe.exists() {
            return std::fs::rename(&new, exe);
        }
        std::fs::rename(exe, &old)?;
        std::fs::rename(&new, exe).inspect_err(|_| {
            let _ = std::fs::rename(&old, exe);
        })
    })();
    result.map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("Couldn't write to {}. {e}", exe.display())
    })
}

pub fn tidy(exe: &Path) {
    let (new, old) = beside(exe);
    let _ = std::fs::remove_file(new);
    let _ = std::fs::remove_file(old);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    fn pair(n: u8) -> KeyPair {
        KeyPair::from_seed(Seed::new([n; 32]))
    }

    fn next() -> Version {
        let v = running();
        [v[0], v[1], v[2] + 1]
    }

    #[test]
    fn a_signed_newer_release_is_offered_and_downloaded() {
        let (keys, exe) = (pair(1), b"MZ the new app".to_vec());
        let note = describe(next(), &exe, &keys.sk[..]).unwrap();
        let get = |path: &str, _| {
            Ok(if path.ends_with(NOTE) {
                note.clone().into_bytes()
            } else {
                assert!(path.ends_with(&format!("/v{}/Postmortem.exe", name(next()))));
                exe.clone()
            })
        };
        let release = newer(get, &hex(&keys.pk[..])).unwrap().unwrap();
        assert_eq!(release.version, next());
        assert_eq!(download(get, &release).unwrap(), exe);
        for swapped in [b"MZ the bad app".to_vec(), exe[..5].to_vec(), Vec::new()] {
            assert!(download(|_, _| Ok(swapped.clone()), &release).is_err());
        }
    }

    #[test]
    fn older_and_equal_releases_are_never_offered() {
        let keys = pair(1);
        for v in [running(), [0, 0, 9]] {
            let note = describe(v, b"MZ", &keys.sk[..]).unwrap();
            let found = newer(|_, _| Ok(note.clone().into_bytes()), &hex(&keys.pk[..]));
            assert_eq!(found, Ok(None));
        }
    }

    #[test]
    fn a_note_that_was_not_signed_by_us_is_refused() {
        let keys = pair(1);
        let key = hex(&keys.pk[..]);
        let good = describe([1, 2, 3], b"MZ", &keys.sk[..]).unwrap();
        assert!(read(good.as_bytes(), &key).is_ok());
        assert!(read(good.as_bytes(), &hex(&pair(2).pk[..])).is_err());
        assert!(read(good.replace("1.2.3", "9.9.9").as_bytes(), &key).is_err());
        for n in 0..good.trim_end().len() {
            let mut bytes = good.clone().into_bytes();
            bytes[n] ^= 1;
            assert!(read(&bytes, &key).is_err(), "byte {n}");
        }
        for junk in [
            "",
            "\n",
            "postmortem 1.2.3",
            "<html>Not found</html>",
            "a\nzz",
        ] {
            assert!(read(junk.as_bytes(), &key).is_err(), "{junk}");
            assert!(read(junk.as_bytes(), "").is_err());
        }
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version("0.10.0") > version("0.9.9"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "+1.2.3", "1..3"] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_built_in_key_is_a_real_key() {
        assert!(PublicKey::from_slice(&unhex(KEY).unwrap()).is_ok());
    }

    #[test]
    fn a_running_exe_is_swapped_and_tidied() {
        let dir = std::env::temp_dir().join(format!("postmortem-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Postmortem.exe");
        std::fs::copy(r"C:\Windows\System32\waitfor.exe", &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["/t", "30", "PostmortemSwapTest"])
            .spawn()
            .unwrap();
        replace(&exe, b"one").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"one");
        child.kill().unwrap();
        child.wait().unwrap();
        replace(&exe, b"two").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"two");
        tidy(&exe);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "uses the internet"]
    fn github_answers_and_limits_hold() {
        let page = fetch("/sonder-studio/postmortem/raw/main/LICENSE", 64 * 1024).unwrap();
        assert!(String::from_utf8_lossy(&page).contains("GNU GENERAL PUBLIC LICENSE"));
        assert!(fetch("/sonder-studio/postmortem/raw/main/LICENSE", 1000).is_err());
        assert!(fetch("/sonder-studio/postmortem/releases/download/v0/none", 1000).is_err());
    }
}
