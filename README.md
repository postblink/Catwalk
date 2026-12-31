![Catwalk — A local library for 3D printing](docs/brand/header.png)

**Find the model you meant to print.** Point Catwalk at the folders you already use. Browse by picture, search by name, and turn a model around without opening your slicer. Your files stay where they are. Catwalk never moves, renames, or edits them.

[Download Catwalk](https://github.com/postblink/Catwalk/releases/latest) · [Installation](docs/INSTALL.md) · [User guide](docs/GUIDE.md) · [Report a problem](https://github.com/postblink/Catwalk/issues/new)

Free and open source for **Windows, macOS and Linux**. No account or subscription.

> **Which version am I looking at?** The [first public preview, v0.1.0](https://github.com/postblink/Catwalk/releases/tag/v0.1.0), includes the library, search, tags, collections and 3D viewer. Its installers are unsigned. The Windows screenshots below show the new interface coming in **0.2.1**. The Microsoft Store edition isn't available yet.

![The Studio library with colorful 3MF previews, a print next tag and a saved search for vases](docs/screenshot.jpg)

## Start with one folder

1. Choose **Use an existing folder** and pick a folder of models. On v0.1.0, check that your files are visible, then click **Scan now**. [Don't scan an empty network mount](docs/GUIDE.md#use-a-nas-or-external-drive) on that version: you can lose tags.
2. Open a model and give it a tag like `print next`. Use that tag in the sidebar to get back to your shortlist.
3. Search for something you collect, like `vase`, and save the search. Unlike a tag, a saved search picks up new matches when you scan again.

## Check the model before you slice

Is that the tall vase or the short one? Select it to see dimensions and triangle count. Choose **Expand** to orbit, zoom or inspect the wireframe.

![Aurora vase in the detail pane with dimensions, triangle count and the option to open it in Bambu Studio](docs/viewer.jpg)

| Files | What you can see |
| --- | --- |
| STL and OBJ | Rendered thumbnails and an interactive mesh |
| 3MF | An embedded preview when present, an interactive model and supported colors. Slicer projects can also include print time, layer height and nozzle information. |
| G-code | A searchable file entry, without a toolpath viewer |

![Expanded view of the fluted Aurora vase with teal, coral and cream bands](docs/expanded.jpg)

The picture in the grid can come from your slicer. The 3D view comes from the geometry in the file. They can differ, especially on painted or multi-plate projects. Check plate layout, filament assignments and scale in your slicer before printing.

## Coming in 0.2.1

- **Go straight to the slicer.** Open the original file in Bambu Studio, OrcaSlicer, PrusaSlicer or Cura, choose another app, or show it in its folder. If you save changes in the slicer, you're working on the original.
- **Sort and tag a batch.** Sort by name, date modified, size or type. Review suggested tags separately and accept only the ones you want.
- **Keep your organization.** If a drive goes offline, Catwalk keeps the index. You can point a library at a new location if its folder moves.
- **Back up the catalog.** Export tags, notes, indexed metadata and collections to JSON. Restore into an empty database, then scan again to rebuild previews. **Back up the model files separately.** The JSON includes paths and may contain private notes.
- **Choose when to update.** Direct builds can check GitHub at startup. You decide whether to install. Debian and RPM packages link to the release page, and the Store handles its own updates.

[Read the guide](docs/GUIDE.md) · [Privacy](PRIVACY.md)

## Help improve Catwalk

If a model looks wrong, [open an issue](https://github.com/postblink/Catwalk/issues/new) with your Catwalk version, operating system, file format and the slicer that saved it. A cropped screenshot or a small example you can share helps. Please leave private paths, customer files and library backups out of public reports.

If Catwalk saves you time, you can [support development on Ko-fi](https://ko-fi.com/postblink). Donations are optional and don't unlock features.

<details>
<summary>Build Catwalk from source</summary>

## Development

Prerequisites: Rust (stable), Node.js 24, pnpm 11 and the [Tauri prerequisites for your platform](https://v2.tauri.app/start/prerequisites/).

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Common scripts:

```sh
pnpm check       # type-check with svelte-check
pnpm test        # run the Vitest suite
pnpm build       # build the SvelteKit front end
pnpm tauri build # build a desktop bundle for your platform
```

Rust checks run from `src-tauri/` (run `pnpm build` once first, because the Tauri build expects the front end in `build/`):

```sh
cargo test                   # unit tests, including in-memory SQLite tests
cargo clippy --all-targets   # lints
cargo fmt --all -- --check   # formatting
```

Pull requests run the same checks in CI (`.github/workflows/ci.yml`), with the Rust ones on Linux, Windows and macOS.

> On Linux, the `tauri` script sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` and
> `WEBKIT_DISABLE_COMPOSITING_MODE=1` to work around a WebKitGTK + GBM
> rendering crash seen on many distros. These are no-ops on macOS and Windows.

</details>

## License

[AGPL-3.0-or-later](./LICENSE). If you run a modified version of Catwalk as a network service, you must offer its source to your users.