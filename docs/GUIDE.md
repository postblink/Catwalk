# Using Catwalk

[Install Catwalk](INSTALL.md) · [Search](#find-a-model-and-save-the-search) · [Shortcuts](#selection-shortcuts) · [Viewer](#inspect-a-model) · [Slicers](#open-a-file-in-your-slicer) · [Network drives](#use-a-nas-or-external-drive) · [Backups](#back-up-and-restore-your-libraries) · [Troubleshooting](#troubleshooting)

The [public download](https://github.com/postblink/Catwalk/releases/tag/v0.1.0) is **v0.1.0**. The screenshots show the upcoming **0.2.1** interface. I've marked the steps that need that version. If you're using v0.1.0, the first difference you'll hit is that you need to click **Scan now** yourself.

## Scan your first folder

1. On **Welcome to Catwalk**, click **Use an existing folder**. Choose the folder that holds your models. Catwalk looks in subfolders too. On v0.1.0, pick a folder you're happy to keep using: you can't add another one or change its location in the app yet.
2. On v0.1.0, check that you can see your files, especially on a [NAS](#use-a-nas-or-external-drive), then click **Scan now** above the grid. In 0.2.1 the first scan starts automatically.
3. When the scan finishes, click a model. Look for its filename and relative path at the top of the details pane. That's how I tell two files named `bracket.stl` apart.

Catwalk indexes the files where they are. It doesn't move, rename, or edit them. After you save more files to the folder, click **Scan now** again to pick them up.

Starting from scratch? Choose **Create a new library folder**, fill in **Library name** and **Folder name**, choose a **Parent location**, then click **Create library**. Save models there with your slicer or file manager. **Detect common slicer folders** checks a few likely locations. Pick one marked **found** if it's where you keep your files. This looks for folders, not installed apps.

![Catwalk library with model thumbnails, search, and the sidebar for tags and collections](screenshot.jpg)

## Find a model and save the search

Say you want the brackets you still need to print. Give those models a `to-print` tag using the [steps below](#tag-one-model-or-a-whole-batch), then:

1. Type `bracket` in **Search models…**. Catwalk matches text in filenames and relative paths, so a file named `left.stl` in a `Brackets` folder matches too.
2. Click `to-print` under **Tags**. Use the sidebar for tags rather than typing them into the search box.
3. Click **Save** beside **Collections**, enter `Brackets to print`, then click **Save**. The first **Save** only appears when a search or filter is active.
4. Click the collection later to run the same search in the active library. It picks up new matches automatically. **Delete collection** removes the saved search, not the files or their tags.

To start over, click the **×** in the search box and **Clear** beside **Tags**. In 0.2.1, **All models** clears both. You can also sort by **Name**, **Date modified**, **Size**, or **Type** in 0.2.1. Click the arrow to reverse the order.

## Tag one model or a whole batch

Click one model, type a tag in **Add a tag…**, and press **Enter** or click **+**. Click **×** on a tag to remove it from that model.

For a batch, select more than one card, type the tag in **Tag selected…**, and click **Apply**. Click **Clear** in the selection bar when you're done.

### Selection shortcuts

| Action | Result |
| --- | --- |
| Click a card | Select just that model and open its details. |
| Ctrl+click (Command+click on Mac) | Add or remove one card without changing the others. |
| Click a card, then Shift+click another | Select the range between them, including both ends. |
| Esc while naming a collection | Cancel without saving. |
| Esc in an expanded preview | Return to the details pane. |

### Review suggestions

Under **Suggested** in the details pane, click the check mark to accept a guess from the filename or slicer settings, or **×** to dismiss it. In v0.1.0 the sidebar includes suggestions in its tag counts and results.

**0.2.1:** The sidebar separates **Suggested tags** from confirmed **Tags**. **Untagged** finds models with no confirmed tags, even if they have suggestions. Expand **Suggested tags** and choose one to review the matches. Narrow them with search if needed. Check the count before you click **Add tag to all** or **Dismiss all**: those buttons affect every result shown, not just the cards you've selected.

## Inspect a model

Click a single STL, OBJ, or 3MF. Drag with the left mouse button to rotate, drag with the right to pan, and scroll to zoom. Click **Wireframe** to see the mesh and **Expand** for a larger view. Press **Esc** or click **Close** to go back.

![Catwalk's model viewer and the file details beside the preview](viewer.jpg)

A 3MF can include color, a preview image, and slicer settings. Look for **Print time**, **Filament**, **Layer height**, and **Nozzle** when the project includes them. In 0.2.1 you may also see **Dimensions** and **Triangles** for a 3MF. Check the settings in your slicer before you print.

Catwalk also indexes G-code (`.gcode`, `.gco`, `.g`), but it doesn't draw toolpaths. STEP and STP files aren't indexed.

## Open a file in your slicer

On **v0.1.0**, use the path under the filename to open the original file from your slicer.

**0.2.1:** Select one model. If Catwalk finds a slicer, click the button with its name, for example **Open in OrcaSlicer**. The arrow beside it lists other apps and **Choose another app…**. If Catwalk didn't find any, click **Open in…** and choose the program itself: a Windows `.exe`, a Mac `.app`, or a Linux executable. Catwalk offers the last slicer you used when it's still available.

**Show in folder** opens the file's location. Your slicer gets the original file. If you're experimenting with a project, save your changes under a new name in the slicer.

## Use a NAS or external drive

Mount the share or connect the drive in your operating system. Open a model from the folder in your file manager before you scan. On the welcome screen, click **Use an existing folder** and choose the mounted folder. Keep the same drive letter or mount point between sessions. The index and tags stay on this computer, even when the files live on a NAS.

**On v0.1.0, don't scan an empty mount point or a partly readable share.** If the folder exists but files aren't visible, a scan can remove their index entries and tags. Reconnect the drive at its original path and check that the files are there first.

In **0.2.1**, if you see **This library's folder isn't answering**, you can still browse, search, and tag while Catwalk checks again. Wake the NAS or reconnect the drive, then click **Scan now**. Check permissions if the scan reports unreadable files. Catwalk skips NAS housekeeping folders such as `#recycle` and `@eaDir`.

A **File missing** badge in 0.2.1 means Catwalk has kept the entry and its tags. **Remove missing…** is for files you know are gone for good. It can permanently remove their tags unless Catwalk finds an identical copy. It isn't offered when every file is missing.

## Add or move a library (0.2.1)

- To index another folder, click **Add** beside **Libraries**. Choose a folder and Catwalk scans it. Click a library name to switch between folders.
- To change the sidebar name, click the library's **Library settings** gear, edit **Name**, and click **Rename**. The folder on disk keeps its name.
- If you moved a folder, open **Library settings** or click **Find folder…** in the warning. Click **Change…** and choose the new location. If Catwalk asks **Use this folder?**, check how many files matched before clicking **Use folder**. If the count looks wrong, cancel and check that you chose the right folder level. Catwalk rescans and looks for moved files by content.

Wait for a scan to finish before changing the folder. Don't use **Remove library…** to fix a path. It leaves the files on disk but deletes that library's tags.

## Back up and restore your libraries

On **v0.1.0**, [copy the data folder with Catwalk closed](INSTALL.md#back-up-before-upgrading). The JSON backup tools below are new in **0.2.1**.

1. Click **Backup & Restore** in the sidebar, then **Save backup…**. Choose where to save the JSON file and wait for **Backup saved**. One file covers all your libraries, including paths, indexed details, metadata, tags, and saved collections.
2. Back up the actual model folders separately. The JSON contains neither the models nor the preview caches. Keep it private: it can contain paths and notes.
3. On a fresh installation, put the models back at the saved paths if possible. Before adding a library, click **Restore a Catwalk backup** on the welcome screen, then **Restore into empty database…**. Confirm and select the JSON file.
4. Check the libraries and tags. If a folder moved, [point Catwalk at its new location](#add-or-move-a-library-020). Run **Scan now** in each library to rebuild 3MF previews.

Restore won't merge with an existing index or saved collections. If it refuses, check that the destination is empty and that you selected a Catwalk JSON backup, not `catwalk.db`. Both export and restore have a 256 MiB file limit.

## Troubleshooting

- **No models indexed yet.** Check the folder, then click **Scan now**. Catwalk skips dotfiles and doesn't follow symlinks inside the library. Try a supported file directly in the folder.
- **No models match your search or filter.** Clear both the search and the tag filter. In 0.2.1 you can click **Show all models** in the empty grid.
- **A cube instead of a picture.** Open the model. A 3MF without an embedded preview can still work in the 3D viewer. After restoring a backup, click **Scan now** to rebuild the previews that are in your files.
- **Embedded preview (interactive view unavailable).** You're seeing a picture from the file. Try opening the original in your slicer. Catwalk won't load a file larger than 256 MiB into the interactive viewer.
- **Stuck on Loading… or can't open the database?** See [startup and recovery](INSTALL.md#if-catwalk-wont-start). Don't delete the database to get past the loading screen.

If you're still stuck, [open an issue](https://github.com/postblink/Catwalk/issues). Include your OS, Catwalk version, file format, and the steps that led to the problem. Remove private paths and only share a sample model if you have permission to do so.
