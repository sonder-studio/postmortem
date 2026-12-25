<div align="center">

<img src="docs/logo.png" width="112" alt="Postmortem logo" />

# Postmortem

**Why did my PC crash?**<br />
Finds your crashes, explains them in plain English and gives you fixes in order.

**For Windows**

<a href="https://github.com/sonder-studio/postmortem/releases/latest"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/buttons/download-dark.webp" /><source media="(prefers-color-scheme: light)" srcset="docs/buttons/download-light.webp" /><img src="docs/buttons/download-dark.webp" width="127" height="48" alt="Download" /></picture></a>

[Features](#features) &nbsp;·&nbsp; [Get it](#get-it) &nbsp;·&nbsp; [Privacy](#privacy) &nbsp;·&nbsp; [How it decides](#how-it-decides) &nbsp;·&nbsp; [Report a bug](https://github.com/sonder-studio/postmortem/issues)

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/overview-dark.webp" />
  <img src="docs/overview-light.webp" width="860" alt="Postmortem showing the likely cause, a graph of crashes and how sure it is" />
</picture>

<br /><br />

https://github.com/user-attachments/assets/59590770-3a27-44ca-bcd0-42f668117fc9

<sub>The sound starts muted.</sub>

</div>

<br />

Windows keeps a record of every blue screen and sudden restart, then hides it behind Event Viewer and codes like `0x139`. Postmortem reads that record and tells you what it means.

## Features

| What you get | How |
| --- | --- |
| **A straight answer** | One likely cause, how sure it is, and the evidence for and against it. |
| **Fixes in order** | Cheapest and safest first, with steps you can tick off as you go. |
| **Every crash in one place** | Blue screens and sudden stops, newest first, with what Windows wrote down. |
| **Patterns you'd miss** | Crashes over time, by type and by time of day. |
| **379 stop codes** | Search any code or name, even one from someone else's PC. |
| **A way out when you're stuck** | Copies the facts as a prompt you can paste into any AI chat. |
| **Light on the system** | One native app written in Rust. It uses about 10 MB of memory and rests when nothing moves. |

<table>
  <tr>
    <td><img src="docs/crashes.webp" alt="The crash log with one crash open" /></td>
    <td><img src="docs/fixes.webp" alt="A fix with its steps open" /></td>
  </tr>
  <tr>
    <td><img src="docs/codes.webp" alt="Searching the stop code library" /></td>
    <td><img src="docs/graphs.webp" alt="Crashes by type and by time of day" /></td>
  </tr>
</table>

## Get it

Download it from [the latest release](https://github.com/sonder-studio/postmortem/releases/latest):

| File | What it does |
| --- | --- |
| `Postmortem-Setup-x.y.z.exe` | Installs it for you, with no admin rights needed. |
| `Postmortem.exe` | Runs as it is, with nothing to install. |

The files aren't signed with a paid Windows certificate, so SmartScreen may warn you the first time. Choose **More info**, then **Run anyway**. You can check your download against `SHA256SUMS.txt`.

To remove it, open **Settings**, then **Apps**. You choose whether your crash history goes too.

It has been tested on Windows 11.

### Build it yourself

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/sonder-studio/postmortem.git
cd postmortem
powershell -ExecutionPolicy Bypass -File scripts/release.ps1
```

The app is then at `target\release\Postmortem.exe`.

## Privacy

- **No telemetry and no account.** Your history stays in `%LOCALAPPDATA%\Postmortem`.
- **It only goes online for updates.** With automatic updates on, it asks GitHub for the latest version about once a day. With them off, it only asks when you press **Check now**. Nothing about you or your PC is sent, though GitHub sees your IP address as it would for any download.
- **Updates have to be signed.** The app refuses any update that wasn't signed with Postmortem's own key.
- **No admin rights needed to scan.** It only reads the Windows event log.
- **One system change, only if you ask.** It can turn on crash dumps, and Windows asks you first.
- **Links open in your own browser,** and only when you click them.
- **The AI prompt is only copied.** It leaves out your PC name, username and serial numbers, and you can read it first.

## How it decides

There's no AI inside. The verdict comes from rules that anyone can read in [`crates/diagnose`](crates/diagnose/src/lib.rs), and the stop codes are in [`rules`](rules).

It looks at all your crashes together, since one stop code rarely proves anything. If the evidence is thin, it says so. Treat the answer as a strong lead, not proof.

Postmortem doesn't read crash dump files yet, so it can't name the exact driver.

## Shortcuts

| Keys | What they do |
| --- | --- |
| `Ctrl+1` to `Ctrl+5` | Switch screens |
| `F5` or `Ctrl+R` | Scan again |

## Working on it

```powershell
cargo test
cargo build --profile quick
```

To draw every screen to a folder and check that clicks and keys work:

```powershell
$env:POSTMORTEM_SHOTS = "shots"
cargo test -p postmortem-app -- --include-ignored
```

| Folder | What's inside |
| --- | --- |
| `app` | The window and everything you see |
| `crates/collect` | Reads the event log |
| `crates/diagnose` | Works out the likely cause |
| `crates/knowledge` | Looks up stop codes |
| `crates/engine` | Ties them together and keeps the history |
| `crates/cli` | The same scan from a terminal |
| `crates/update` | Finds, checks and installs updates |
| `rules` | Stop codes and their fixes |

Want to help? [CONTRIBUTING.md](CONTRIBUTING.md) covers bug reports and pull requests.

## Credits

- Interface: [Slint](https://slint.dev), used under GPL-3.0
- Icons: Solar Bold Duotone by 480 Design, CC BY 4.0, converted to path data
- Fonts: Inter and Geist Mono, SIL Open Font License
- Video music: Ethereal Pulse by [Surf House Productions](https://surf-house-productions.bandcamp.com), from [Free Stock Music](https://www.free-stock-music.com), CC BY 4.0, shortened and mixed

## License

[GPL-3.0](LICENSE)

<br />

<div align="center">

Made with ❤️ by [kua8](https://github.com/kua8) at [Sonder Studio](https://madebysonder.eu)

</div>
