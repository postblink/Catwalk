# Install Catwalk

Download **[Catwalk v0.1.0](https://github.com/postblink/Catwalk/releases/tag/v0.1.0)**. Under **Assets**, pick one file for your computer. You don't need the source code archives or any development tools.

**0.2.0 isn't published yet.** That's the version on `main` and in the [guide screenshots](GUIDE.md#scan-your-first-folder). The v0.1.0 download needs a manual first scan and doesn't have the new library settings, slicer buttons, JSON backups, or update checker.

[Windows](#windows) · [macOS](#macos) · [Linux](#linux) · [Upgrading](#back-up-before-upgrading) · [Startup problems](#if-catwalk-wont-start)

The v0.1.0 builds are unsigned. I recommend checking your download before you open it. Run the command for your platform in the folder where you saved the file. Compare the result with the SHA-256 digest beside that exact asset on GitHub. If they differ, don't run it. A match confirms that you got the file GitHub lists, not the identity of the publisher.

## Windows

Download `Catwalk_0.1.0_x64-setup.exe` for 64-bit Windows. If you need an MSI, use `Catwalk_0.1.0_x64_en-US.msi` instead. You only need one installer.

In PowerShell, check the file you chose. For the EXE:

```powershell
Get-FileHash .\Catwalk_0.1.0_x64-setup.exe -Algorithm SHA256
```

Double-click the installer and follow the prompts. If SmartScreen says **Windows protected your PC**, choose **More info** and then **Run anyway** only if you trust the download. If Windows 11 Smart App Control blocks it outright, don't turn that protection off for Catwalk. Wait for a signed build.

## macOS

In **About This Mac**, look for **Chip** or **Processor**. For Apple silicon, download `Catwalk_0.1.0_aarch64.dmg`. The v0.1.0 release also lists `Catwalk_0.1.0_x64.dmg` for Intel Macs. I don't have an Intel Mac to test on, and the upcoming 0.2.0 Mac build targets Apple silicon only.

In Terminal, check the disk image you downloaded. For Apple silicon:

```sh
shasum -a 256 Catwalk_0.1.0_aarch64.dmg
```

Open the disk image, drag **Catwalk** to **Applications**, and open it from there. If Gatekeeper blocks it, go to **System Settings → Privacy & Security** after the first attempt. Choose **Open Anyway** for Catwalk only if you trust the download. On older versions of macOS, right-clicking Catwalk in Applications and choosing **Open** may give you the confirmation prompt.

## Linux

The release has three x86-64 downloads. Pick one. In a terminal, check the file first, substituting its name if you chose a package instead of the AppImage:

```sh
sha256sum Catwalk_0.1.0_amd64.AppImage
```

### AppImage

Move the AppImage somewhere you want to keep it. In that folder, make it executable once, then run it:

```sh
chmod +x Catwalk_0.1.0_amd64.AppImage
./Catwalk_0.1.0_amd64.AppImage
```

### Debian or Ubuntu

```sh
sudo apt install ./Catwalk_0.1.0_amd64.deb
```

### Fedora or RHEL

```sh
sudo dnf install ./Catwalk-0.1.0-1.x86_64.rpm
```

For the `.deb` or `.rpm`, start Catwalk from your applications menu after installation.

## First launch

On **Welcome to Catwalk**, click **Use an existing folder** and choose the folder that holds your models. On v0.1.0, click **Scan now**. If your files live on a [network drive](GUIDE.md#use-a-nas-or-external-drive), make sure they're visible before scanning. Click a card to [inspect the model](GUIDE.md#inspect-a-model).

## Back up before upgrading

If you already use v0.1.0, keep a copy of your index before trying a newer build. Scanning the models again won't recreate your manual tags or saved searches.

1. Quit Catwalk completely. Back up your model folders separately.
2. Copy the **whole data folder** for your GitHub installation to a safe location. Keep `catwalk.db` together with any `catwalk.db-wal` and `catwalk.db-shm` files. Don't copy just the database while Catwalk is running.

   | Platform | Data folder |
   | --- | --- |
   | Windows | `%APPDATA%\wtf.postblink.catwalk` |
   | macOS | `~/Library/Application Support/wtf.postblink.catwalk` |
   | Linux | `~/.local/share/wtf.postblink.catwalk` or `$XDG_DATA_HOME/wtf.postblink.catwalk` if you set `XDG_DATA_HOME` |

3. When 0.2.0 is available, install it under the same user account and open Catwalk. It upgrades the existing database in place. It tries to save a `catwalk.db.before-v…` copy first, but the upgrade can proceed if that copy fails.
4. Check your tags and collections, reconnect any drives, and click **Scan now** for each library to refresh model details. Then [save a JSON backup](GUIDE.md#back-up-and-restore-your-libraries).

Don't open the upgraded database with v0.1.0. If you need to go back, quit Catwalk, set the upgraded data folder aside intact, and use your original v0.1.0 copy with the old app. Changes made since that backup won't be in it.

## Moving to the Microsoft Store edition (0.2.0)

The Store edition isn't published yet. When it's available, it will keep a separate catalog in `%USERPROFILE%\.catwalk`. Installing it won't import your existing tags. If you're on v0.1.0, first follow the upgrade steps above with the direct download of 0.2.0.

In the direct build, choose **Backup & Restore → Save backup…**. Quit Catwalk, open the Store edition and [restore the JSON backup](GUIDE.md#back-up-and-restore-your-libraries) **before adding a folder**. Check your tags and collections. Click **Scan now** in each library to rebuild previews. Keep the backup until you've checked the result. Changes don't sync between editions.

The Microsoft Store handles updates for its edition. The steps below are for direct downloads.

## Check for updates

For **v0.1.0**, check [GitHub Releases](https://github.com/postblink/Catwalk/releases) yourself. You'll need to install the next release manually.

In **0.2.0**, GitHub builds check for updates at startup. Click **Check for updates** in the sidebar to check manually. In the notice, uncheck **Check for updates when Catwalk starts** to turn off the automatic check.

When an update is available, choose **Update now** or **Later**. Catwalk verifies the update's signature before installing it. For `.deb` and `.rpm` installations, use **Open release page** and install the new package yourself. See [Privacy](../PRIVACY.md) for what stays on your computer.

## If Catwalk won't start

**v0.1.0 stays on Loading…:** Quit Catwalk completely and open it again. This version can try to load the library before the database is ready. If it keeps happening, leave the data folder intact and report the problem.

**0.2.0 reports a database problem:** Check free disk space and write access to the data folder, then click **Try again**. If the message says a newer Catwalk last opened the library, use that version or a newer one. Don't start empty just to get around a version mismatch.

If the database is damaged, use **Show the file** to locate it and keep a copy before attempting recovery. Under **Other ways to carry on**, a dated **Go back to the copy from** option restores the state before an upgrade, if a copy exists. **Start empty or restore a backup file…** sets the current database aside and opens a fresh one. On the welcome screen, choose **Restore a Catwalk backup** before adding any folders. Neither recovery option restores missing model files.

If you need help, [open an issue](https://github.com/postblink/Catwalk/issues) with your OS, installer filename, version, and the exact error. Redact private paths from **Details for a bug report** if that section appears. Please don't attach your database or backup.
