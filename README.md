![Catwalk — A local library for 3D printing](docs/brand/header.png)

**Find the model you meant to print.** Point Catwalk at the folders you already use. Browse by picture, search by name, and turn a model around without opening your slicer. Your files stay where they are. Catwalk never moves, renames, or edits them.

[Download Catwalk](https://github.com/postblink/Catwalk/releases/latest) · [Installation](docs/INSTALL.md) · [User guide](docs/GUIDE.md) · [Report a problem](https://github.com/postblink/Catwalk/issues/new?template=bug_report.yml)

Free and open source for **Windows, macOS and Linux**. No account or subscription.

**[Catwalk 0.2.1](https://github.com/postblink/Catwalk/releases/tag/v0.2.1)** · [Windows 11 x64](docs/INSTALL.md#windows) (unsigned) · [Mac with Apple silicon](docs/INSTALL.md#macos) (signed and notarized) · [Linux x86-64](docs/INSTALL.md#linux)

> **Upgrading from 0.1.0?** Quit Catwalk and [copy your data folder](docs/INSTALL.md#back-up-before-upgrading) before installing. The upgrade changes your catalog in place.

![The Studio library with colorful 3MF previews, a print next tag and a saved search for vases](docs/screenshot.jpg)

*The screenshots show a demo library on Windows.*

## Start with one folder

1. Choose **Use an existing folder** and pick a folder of models. The first scan starts automatically.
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

## Organize your library

- **Go straight to the slicer.** Open the original file in Bambu Studio, OrcaSlicer, PrusaSlicer or Cura, choose another app, or show it in its folder. If you save changes in the slicer, you're working on the original.
- **Sort and tag a batch.** Sort by name, date modified, size or type. Review suggested tags separately and accept only the ones you want.
- **Keep your organization.** If a drive goes offline, Catwalk keeps the index. You can point a library at a new location if its folder moves.
- **Back up the catalog.** Export tags, notes, indexed metadata and collections to JSON. Restore into an empty database, then scan again to rebuild previews. **Back up the model files separately.** The JSON includes paths and may contain private notes.
- **Choose when to update.** Direct builds can check GitHub at startup. You decide whether to install. Windows, Mac and AppImage installations can install signed updates. For a DEB or RPM, install the new package yourself.

[Read the guide](docs/GUIDE.md) · [Privacy](PRIVACY.md)

## Help improve Catwalk

If a model looks wrong, [open an issue](https://github.com/postblink/Catwalk/issues/new?template=bug_report.yml) with your Catwalk version, operating system, file format and the slicer that saved it. A cropped screenshot or a small example you can share helps. Please leave private paths, customer files and library backups out of public reports.

If Catwalk saves you time, you can [support development on Ko-fi](https://ko-fi.com/postblink). Donations are optional and don't unlock features.

[Build and contribute](CONTRIBUTING.md) · [Suggest a feature](https://github.com/postblink/Catwalk/discussions) · [Release history](https://github.com/postblink/Catwalk/releases)

## License

[AGPL-3.0-or-later](./LICENSE). If you run a modified version of Catwalk as a network service, you must offer its source to your users.
