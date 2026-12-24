# Contributing to Postmortem

Thanks for wanting to help. Bug reports, ideas, better fixes for a stop code and pull requests are all welcome.

## Before you start

- **Found a bug?** Open an [issue](https://github.com/sonder-studio/postmortem/issues/new). Say which version of Postmortem and Windows you have, what you did and what happened instead.
- **Got a wrong or unhelpful verdict?** Include the stop code and what turned out to be the real cause. Check any text or screenshot for private details before you post it.
- **Want to add a feature?** Open an issue first so we can agree on it before you spend time on it. Bug fixes, stop code fixes and documentation can go straight to a pull request.

## Setting up

You need Windows, [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/sonder-studio/postmortem.git
cd postmortem
cargo run --profile quick -p postmortem-app
```

Run the same checks as CI before you push:

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked
cargo build --workspace --locked
cargo test --workspace --locked
```

## Pull requests

- Keep one change per pull request. A small, focused change is reviewed much faster.
- Say what changed and why, and which Windows version you tested on.
- Test it in the real app, and add screenshots if it changes how something looks.
- If you change a stop code or a fix in [`rules`](rules), link to where the information comes from.
- Postmortem has no telemetry and only goes online for updates. Changes have to keep it that way.
- Keep code comments to a minimum. Match the style of the code around your change.
- Do not commit generated files, build output or your own settings.
- Write the title as a [Conventional Commit](https://www.conventionalcommits.org/en/v1.0.0/): `fix(crashes): keep the open crash in view after a scan`. The description starts lowercase and has no period at the end. The types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore` and `revert`.
- CI checks the title, then checks the formatting and lints, builds and tests the code on Windows. It runs by itself for people in [`.github/VOUCHED.td`](.github/VOUCHED.td). For anyone else it waits until a maintainer adds the `run-ci` label, and the pull request is marked `unverified` until it has been looked at.

## License

Postmortem is licensed under the [GPL-3.0](LICENSE). By sending a pull request you agree that your contribution is released under the same license.
