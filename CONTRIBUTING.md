# Contributing to Catwalk

## Report a problem

Check the [installation notes](docs/INSTALL.md) and [troubleshooting steps](docs/GUIDE.md#troubleshooting), then [search existing issues](https://github.com/postblink/Catwalk/issues). If you don't see the problem, [file a bug report](https://github.com/postblink/Catwalk/issues/new?template=bug_report.yml). For feature ideas, [start a discussion](https://github.com/postblink/Catwalk/discussions).

Reports are public. A few steps using a made-up folder and a simple shape are more useful than a full library. Remove names and paths from screenshots and error messages. Don't post databases, backup files, private models or sensitive security details.

- **A model looks wrong:** Include the file format, the slicer and version that saved it, and whether it's the thumbnail, the interactive view or both. Say what you see in the slicer.
- **A scan missed files:** Mention local storage, a removable drive or a network share, and whether you could open the files outside Catwalk. Don't remove the library to troubleshoot it.
- **A window is blank or cut off:** Include your graphics card, screen resolution, scaling and installer format.

## Build and test

Install [Tauri's prerequisites for your platform](https://v2.tauri.app/start/prerequisites/), stable Rust with rustfmt and Clippy, Node.js (CI uses 22), and pnpm (see `packageManager` in [package.json](package.json)). From the repository root:

```sh
pnpm install --frozen-lockfile
pnpm check
pnpm test
pnpm build
```

Build the frontend before running Rust checks. Tauri embeds files from `build/`.

```sh
cd src-tauri
cargo fmt --all -- --check
cargo clippy --all-targets --locked
cargo test --locked
cd ..
```

To run just the update feed tests, use `pnpm test scripts/update-feed.test.mjs`. See [CI](.github/workflows/ci.yml) for the platform matrix.

**Use a separate OS account or disposable VM to run development builds.** They can open and upgrade the same catalog as an installed copy, even from another checkout. Use sample files, not your everyday library.

- `pnpm tauri dev` opens the desktop app. `pnpm dev` alone only starts the web frontend.
- `pnpm tauri build --no-bundle -- --locked` builds the desktop executable without packaging an installer. You don't need release signing keys.
- The `tauri` script sets two WebKitGTK rendering workarounds on Linux. Use the script rather than calling the Tauri binary directly.

## Send a change

Keep the change focused. Include a regression test for a bug and describe the behavior before and after. For UI changes, note which operating systems you actually ran and include a cropped screenshot with sample data if it helps. A successful build alone doesn't tell me what happened on screen.

Catwalk indexes files in place. Check that the originals are unchanged after your test. If you change scanning or storage, also try a rescan, a restart and an unavailable folder. Verify tags and collections, not just the model count.
