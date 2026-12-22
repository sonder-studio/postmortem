use std::fs;
use std::path::Path;

use ed25519_compact::{KeyPair, Seed};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};

const HELP: &str = "\
Signs releases, so the app can tell they're real.

  sign new <secret key file> <public key file>
  sign release <secret key file> <version> <exe> <note file>";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn make(secret: &str, public: &str) -> Result<(), String> {
    if Path::new(secret).exists() {
        return Err(format!(
            "{secret} already exists. Losing it would end updates for everyone."
        ));
    }
    let mut seed = [0u8; 32];
    // SAFETY: the buffer carries its own length.
    unsafe { BCryptGenRandom(None, &mut seed, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| e.message())?;
    let keys = KeyPair::from_seed(Seed::new(seed));
    if let Some(dir) = Path::new(secret).parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(secret, hex(&keys.sk[..])).map_err(|e| e.to_string())?;
    fs::write(public, hex(&keys.pk[..]) + "\n").map_err(|e| e.to_string())
}

fn release(secret: &str, version: &str, exe: &str, note: &str) -> Result<(), String> {
    let read = |p: &str| fs::read(p).map_err(|e| format!("{p}: {e}"));
    let key = String::from_utf8(read(secret)?).map_err(|e| e.to_string())?;
    let version = update::version(version).ok_or("The version should look like 1.2.3.")?;
    let key = update::unhex(&key).ok_or("That isn't a signing key.")?;
    let text = update::describe(version, &read(exe)?, &key)?;
    update::read(text.as_bytes(), update::KEY)
        .map_err(|_| "This key doesn't match the one in the app.")?;
    fs::write(note, text).map_err(|e| e.to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["new", secret, public] => make(secret, public),
        ["release", secret, version, exe, note] => release(secret, version, exe, note),
        _ => Err(HELP.into()),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
