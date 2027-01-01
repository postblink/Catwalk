# Privacy

Catwalk doesn't require an account or send analytics. You can browse and organize a local library offline.

**What stays on your computer.** Your model files stay where they are, and Catwalk only reads them. Catwalk stores paths, model details, tags, notes, thumbnails and decoded 3D geometry locally. Paths and notes can identify people. Catwalk doesn't upload your catalog. If you pick a network folder, your computer contacts that server to read the files.

**Protecting your data.** Catwalk relies on your operating system's account and file permissions. It doesn't encrypt the catalog or JSON backups. Save exports and copies of your data folder somewhere private. An export contains paths and notes, not the model files. You can delete exports separately from the app.

**When Catwalk goes online.** The GitHub download checks GitHub for updates at startup by default. GitHub receives your IP address with the request. The check doesn't send your models or catalog. To turn it off, click **Check for updates** in the sidebar (this makes one check), then uncheck **Check for updates when Catwalk starts**. You can still check manually. Catwalk only downloads an update if you choose **Update now**. For DEB and RPM packages, you download the new package yourself.

**Links and other apps.** Direct downloads include a support link and a release page link. These open in your browser, where those sites' own policies apply. When you open a model in a slicer, that app gets the file.

**Removing your data.** Uninstalling Catwalk can leave your library's tags and previews behind so they aren't lost by accident. If you want to keep your tags, [save a backup](docs/GUIDE.md#back-up-and-restore-your-libraries) first. To remove the local catalog and its caches, quit Catwalk, check that you haven't put any model files in its [data folder](docs/INSTALL.md#back-up-before-upgrading), then remove that folder. This includes any recovery copies inside it. Manage exported backups separately.

**Microsoft Store builds (not yet available).** The Store package uses a separate catalog in `%USERPROFILE%\.catwalk` and leaves updates to the Store.

Questions? [Open an issue](https://github.com/postblink/Catwalk/issues). Reports are public. Leave out private paths, notes, backups and customer files.
