# Install Catwalk

**Already using 0.1.0? [Back up before upgrading](#back-up-before-upgrading).** If you're moving a catalog to a new computer, [restore your backup](GUIDE.md#back-up-and-restore-your-libraries) before adding any folders.

Open **[Catwalk 0.2.1 on GitHub](https://github.com/postblink/Catwalk/releases/tag/v0.2.1)**. Under **Assets**, choose one installer: [Windows](#windows) · [macOS](#macos) · [Linux](#linux). Skip the `.sig` files, `.app.tar.gz`, `latest.json` and source archives.

Run the command for your platform in the download folder. Compare the result with the SHA-256 digest beside that exact asset on GitHub. If they differ, don't run it. A match confirms that you got the file GitHub lists, not the identity of the publisher.

## Windows

Download `Catwalk_0.2.1_x64-setup.exe` for Windows 11 x64. If you need an MSI, use `Catwalk_0.2.1_x64_en-US.msi` instead. Use the same format for future upgrades. Neither installer is code-signed. The Microsoft Store edition isn't available.

In PowerShell, check the file you chose. For the EXE:

```powershell
Get-FileHash .\Catwalk_0.2.1_x64-setup.exe -Algorithm SHA256
```

Double-click the verified installer and follow the prompts. SmartScreen may warn you about an unknown publisher. If Smart App Control or an administrator blocks installation, don't disable Windows protections to run Catwalk.

## macOS

In **About This Mac**, check **Chip**. Download `Catwalk_0.2.1_aarch64.dmg` for Apple silicon. There's no Intel build for this release. Both the app and disk image are signed and notarized.

In Terminal, check the disk image:

```sh
shasum -a 256 Catwalk_0.2.1_aarch64.dmg
```

Open the disk image, drag **Catwalk** to **Applications**, and open it from there. If macOS blocks it, download the DMG directly from GitHub in your browser rather than opening a copy saved by a chat app. Check the digest again. If it still won't open, keep the exact message for a [bug report](https://github.com/postblink/Catwalk/issues/new?template=bug_report.yml). Don't bypass Gatekeeper.

## Linux

The release has three x86-64 downloads. Pick one. In a terminal, check the file first, substituting its name if you chose a package instead of the AppImage:

```sh
sha256sum Catwalk_0.2.1_amd64.AppImage
```

### AppImage

Move the AppImage somewhere you want to keep it. In that folder, make it executable once, then run it:

```sh
chmod +x Catwalk_0.2.1_amd64.AppImage
./Catwalk_0.2.1_amd64.AppImage
```

If you get a FUSE error, check your distribution's AppImage requirements or use the matching package below.

### Debian or Ubuntu

```sh
sudo apt install ./Catwalk_0.2.1_amd64.deb
```

### Fedora

```sh
sudo dnf install ./Catwalk-0.2.1-1.x86_64.rpm
```

For the `.deb` or `.rpm`, start Catwalk from your applications menu after installation.

## First launch

Click **Use an existing folder** and choose a folder of models. Check that any [network drive](GUIDE.md#use-a-nas-or-external-drive) is connected first. Catwalk scans the folder and its subfolders automatically. Click a card to [inspect a model](GUIDE.md#inspect-a-model). After adding or changing files, click **Scan now**.

## Back up before upgrading

**On 0.1.0, don't scan an empty or partly readable network drive. You can lose tags.** You don't need to scan before upgrading. Scanning the models again won't recreate your manual tags or saved searches.

1. Quit Catwalk completely. Back up your model folders separately.
2. Copy the **whole data folder** for your GitHub installation to a safe location. Keep `catwalk.db` together with any `catwalk.db-wal` and `catwalk.db-shm` files. Don't copy just the database while Catwalk is running.

   | Platform | Data folder |
   | --- | --- |
   | Windows | `%APPDATA%\wtf.postblink.catwalk` |
   | macOS | `~/Library/Application Support/wtf.postblink.catwalk` |
   | Linux | `~/.local/share/wtf.postblink.catwalk` or `$XDG_DATA_HOME/wtf.postblink.catwalk` if you set `XDG_DATA_HOME` |

3. Download 0.2.1 manually and install it under the same user account. Open Catwalk. It upgrades the existing database in place. It tries to save a `catwalk.db.before-v…` copy first, but the upgrade can proceed if that copy fails.
4. Check your tags and collections, reconnect any drives, and click **Scan now** for each library to refresh model details. Then [save a JSON backup](GUIDE.md#back-up-and-restore-your-libraries).

Don't open the upgraded database with v0.1.0. If you need to go back, quit Catwalk, set the upgraded data folder aside intact, and use your original v0.1.0 copy with the old app. Changes made since that backup won't be in it.

## Check for updates

Catwalk checks GitHub at startup by default. Click **Check for updates** in the sidebar to check manually. In the notice, uncheck **Check for updates when Catwalk starts** to turn off the startup check.

- **Windows, macOS and AppImage:** Choose **Update now** or **Later**. Catwalk checks the update signature before installation. This signature is separate from Windows publisher signing. If verification fails, don't run the downloaded file. Check [GitHub Releases](https://github.com/postblink/Catwalk/releases/latest) for a fresh download.
- **DEB and RPM:** Choose **Open release page** and install the new package yourself.

See [Privacy](../PRIVACY.md) for what stays on your computer.

## If Catwalk won't start

**v0.1.0 stays on Loading…:** Quit Catwalk completely and open it again. This version can try to load the library before the database is ready. If it keeps happening, leave the data folder intact and report the problem.

**Catwalk reports a database problem:** Check free disk space and write access to the data folder, then click **Try again**. If the message says a newer Catwalk last opened the library, use that version or a newer one. Don't start empty just to get around a version mismatch.

If the database is damaged, use **Show the file** to locate it and keep a copy before attempting recovery. Under **Other ways to carry on**, a dated **Go back to the copy from** option restores the state before an upgrade, if a copy exists. **Start empty or restore a backup file…** sets the current database aside and opens a fresh one. On the welcome screen, choose **Restore a Catwalk backup** before adding any folders. Neither recovery option restores missing model files.

If you need help, [open an issue](https://github.com/postblink/Catwalk/issues/new?template=bug_report.yml) with your OS, installer filename, version, and the exact error. Redact private paths from **Details for a bug report** if that section appears. Please don't attach your database or backup.
