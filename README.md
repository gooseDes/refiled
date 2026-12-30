# Refiled

Refiled is a Linux file manager with a list, a grid, and an optional spatial canvas for each folder.

> [!WARNING]
> Unlike my other projects, Refiled is a vibe-coded experiment built with AI assistance. It performs real file operations. Try it on expendable files before trusting it with important data.

## Install

**Arch Linux and compatible distributions (x86-64)**

Connect the signed Pacman repository once, then install Refiled.

```sh
bash -c '
  installer=$(mktemp) || exit
  trap "rm -- \"\$installer\"" EXIT
  curl -fsSL https://raw.githubusercontent.com/gooseDes/refiled/main/packaging/arch/setup-pacman.sh -o "$installer" &&
    sudo bash "$installer" &&
    sudo pacman -Syu refiled-bin
'
```

Refiled then updates with the rest of your system when you run `sudo pacman -Syu`. The setup script verifies the repository with a pinned public key and adds the `[refiled]` entry to Pacman.

For a one-time installation, download the Arch package from [GitHub Releases](https://github.com/gooseDes/refiled/releases/latest) and use its filename.

```sh
sudo pacman -U ./refiled-bin-0.9.0-1-x86_64.pkg.tar.zst
```

**Debian 13 (amd64)**

Download the `.deb` from [GitHub Releases](https://github.com/gooseDes/refiled/releases/latest) and use its filename.

```sh
sudo apt install ./refiled_0.9.0-1_amd64.deb
```

Launch **Refiled** from the application menu, or run `refiled /path/to/folder`.

### Command-line options

| Option | Behavior |
| --- | --- |
| `--version` | Print the installed Refiled version. |
| `-w`, `--new-window` | Open a new window for each supplied location. With no locations, open Home. |
| `-s`, `--select` | Open each item's parent folder and select the specified items. Combine with `-w` to use new windows. |
| `-q`, `--quit` | Close all Refiled windows. Windows with a file operation in progress stay open. |

Locations accept paths and file URIs. For example, `refiled -ws ~/Documents/report.pdf` selects the report in a new window.

## Build the packages

Each native package is built on its target distribution. Use Rust 1.92 or newer for builds from source.

**Arch Linux**

```sh
sudo pacman -S --needed base-devel rust gtk4 libadwaita gettext gvfs ffmpeg poppler 7zip bubblewrap
./packaging/arch/build.sh
```

`dist/arch/` contains the installable `refiled-bin` package, the prebuilt archive, and its checksum-pinned `PKGBUILD` and `.SRCINFO`. Keep the archive beside the generated `PKGBUILD` to rebuild the package with `makepkg`.

**Debian 13**

```sh
sudo apt update
sudo apt install build-essential dpkg-dev gettext pkg-config libgtk-4-dev libadwaita-1-dev
./packaging/debian/build.sh
```

Install a current Rust toolchain before running the Debian build. The `.deb` is written to `dist/debian/`.

### Publish a release

On `main`, commit the changes you want in the release and set the new version in `Cargo.toml`. For example, after setting the version to `0.4.0`, run the following commands.

```sh
cargo check
cargo test --locked
git add Cargo.toml Cargo.lock
git commit -m "Release Refiled 0.4.0"
git tag -a v0.4.0 -m "Refiled 0.4.0"
git push --atomic origin main refs/tags/v0.4.0
```

`cargo check` refreshes the lockfile after the version change. The Git tag must match the Cargo version with a `v` prefix. Once both package installation checks pass, [GitHub Actions](https://github.com/gooseDes/refiled/actions/workflows/release.yml) publishes the Arch and Debian packages and their checksums. It then verifies and signs the published Arch package and updates the index on the `pacman` branch. Wait for **Update Pacman repository** to pass before announcing the release.

To resync the latest release, run the [Pacman repository workflow](https://github.com/gooseDes/refiled/actions/workflows/pacman.yml) manually on `main`. It uses the repository's `REFILED_PACMAN_SIGNING_KEY` Actions secret. If the signing key changes, update the checked-in public key and the installer fingerprint, publish a new version, and have users rerun the updated installer.

## Run from source

Install Rust, GTK 4, libadwaita, and the desktop services for browsing Trash and mounting drives.

```sh
sudo pacman -S --needed base-devel rust gtk4 libadwaita gettext gvfs udisks2
cargo run --release
```

The project uses GTK 4.12+, libadwaita 1.5+, and GLib/GIO 2.72+. On another distribution, install the equivalent development packages. To start in a specific folder, use `cargo run -- /path/to/folder`.

## Controls

| Action | Control |
| --- | --- |
| Inspect local files | Select a file and press Space. Left and Right switch files. Space or Esc closes Quick Look. It shows images, the first PDF page, up to 256 KiB of text, and audio or video supported by GTK’s media backend. |
| Check media details | Press Alt+Enter. If available, FFprobe supplies resolution, codec, average frame rate, duration, bit rate, sample rate and channel count. |
| Scrub a video | Hover over a video thumbnail in the grid or list, then move horizontally. Leaving the thumbnail restores the cached frame. |
| Collect files | Press Ctrl+Shift+P or choose **Add to Pocket**. Navigate to the destination and press Ctrl+P to review, remove, copy or move collected items. The pocket holds references for the current window. |
| Work in two folders | Press F3. Navigate the second pane independently and use the copy or move arrows beneath it. The arrow points toward the destination. Press F3 again to close it. |
| Recover a closed tab | Ctrl+Shift+T restores the most recently closed tab with its navigation history. Each window remembers up to 20 closed tabs. |
| Review file operations | Choose **File Operations** from the main menu for the last 100 moves, renames and copies in this window. Undo reverses the latest move or rename group. **Trash Copy** checks a local regular file’s identity and modification tag before moving it to Trash. |
| Organize visually | Right-click selected items to assign a **Color Tag**. Under **Sort files → Group By**, inspect groups by type, date, size or tag and select a whole group. |
| Find duplicate files | Choose **Find Duplicate Files** from the main menu. Refiled scans the current local folder recursively, compares equal-sized files by SHA-256, and skips symbolic links and other devices. Select a result to reveal it. Closing the dialog cancels the scan. |
| Open the canvas | Use the toolbar toggle, or drop a folder at the left edge of the file pane while the canvas is closed. |
| Place or unplace an item | Drag it between the canvas and the file pane. |
| Move the camera | Drag the canvas with the middle mouse button. Use **Show all canvas items** to fit the layout. |
| Resize icons or zoom | Use Ctrl+plus, Ctrl+minus, or Ctrl+scroll. In the file pane they resize icons. On the canvas they change the zoom. You can also pinch on a touchpad to zoom the canvas. |
| Navigate with a mouse | Side buttons 8 and 9 go back and forward in the active tab. |
| Go back with a touchpad | Swipe horizontally to the right with two fingers. Release when the arrow takes on the accent color, or reverse the swipe to cancel. |
| Select files | Drag from a gap between items with the left mouse button to select a rectangle. Ctrl+A selects items in the focused pane, and Esc clears the selection. On the canvas, Ctrl+click toggles an item. |
| Drag files between applications | Drag selected files from the list or grid, or Ctrl+drag them from the canvas. Drop files from another app into the open folder or onto a folder icon to copy them. |
| Save a browser image | Drop the image from a web page onto the file pane, a folder icon, or the canvas. |
| Use the file clipboard | Ctrl+C copies, Ctrl+X marks items to move, and Ctrl+V pastes into the open folder. |
| Use folder commands | Right-click the background to create a file or folder, open a terminal, paste, or show properties. |
| Open another window | Press Ctrl+N to open the current folder in a new window. Right-click a folder, archive, or sidebar location to open that location in a new window. |
| Use tabs | Press Ctrl+T or use the plus button to open a tab. Ctrl+Tab switches tabs and Ctrl+W closes one. Refiled restores the tabs and selected location of the last window you closed. |
| Set Refiled as the default | In **Settings → General → Files and Folders**, choose **Set as Default**. Applications that use the standard FileManager1 interface can also ask Refiled to open a folder and select a file. |
| Manage sidebar locations | Right-click a bookmark, drive, or device for opening options and properties. The Trash menu also offers **Empty Trash…**. |
| Draw a zone | Shift-drag over empty canvas space, then enter a name and choose a color. Right-click inside the zone to edit or remove it. Zones are visual guides and leave files on disk in place. |
| Make a stack | Select several unpinned canvas items and right-click **Stack Selected**. Drag the stack as a group or click to spread its items out. |
| Arrange items | Right-click **Pin in Place** to lock an item against dragging. Nearby centers snap into alignment. A miniature map appears when items extend outside the visible canvas. |
| Keep notes | Right-click the canvas background to create a note. Double-click a note to edit it. |
| Convert a local file | Right-click a supported file and choose **Convert To…**. Refiled saves the result beside the source with a unique name. |
| Compress an image or video | Right-click a local image or video and choose **Compress to Size…**. Enter a maximum size in MB. Refiled uses an available FFmpeg hardware encoder and saves a copy beside the source if it meets the limit. |
| Create an archive | Select one or more local files or folders, right-click the selection, and choose **Compress…**. Select ZIP or 7z. Refiled saves the archive in the selection's parent folder. |
| Run a program | Turn on **Execute as Program** in a local program file's **Properties**, then choose **Run** from its context menu. Windows executables require Wine. |
| Inspect a folder | Click for a scrollable preview, double-click to enter, or press Esc to dismiss the preview. Drag an item from the preview to move it up into the current folder. |
| Browse an archive | Double-click a local archive to browse its contents. Refiled reads the archive listing first and decompresses the selected items when you open or copy them. |
| Extract an archive | Right-click a local archive and choose **Extract Here** or **Extract To…**. Files already at the destination keep their names. When extracting beside an archive on the canvas, the new items appear around it. |
| Sort files | Use **Sort files** in the toolbar to sort by name, modification date, size, or file type. Choose the direction and whether folders come first. Refiled remembers the choices for each folder. |
| Use KDE Connect | Enable **KDE Connect** under **Settings → Devices**. Right-click local files and choose **Send to Device…**, or click a paired device in the sidebar to browse its shared folders. |
| Move items on disk | Drop or throw an item or selection toward a highlighted folder. Click a flying item to stop it. Ctrl+Z undoes the last group of moves. |
| Edit the path | Click the empty part of the path bar or press Ctrl+L. Use the arrow keys to pick a suggestion, Tab to complete it, Enter to open the location, or Esc to leave the editor. |
| Find by typing | Type the start of a name to select an item in the current folder, including items on the canvas. Use Up and Down to cycle through matches, Enter to open the selected item, or Esc to dismiss the query. |
| Open settings | Choose **Settings…** in the main menu or press Ctrl+comma. The General page includes the color scheme, dialog blur, hidden files, smooth scrolling, and icon size. |
| Use Material 3 Expressive | Turn on **Material 3 Expressive** under **Settings → General → Appearance** and choose a **Palette Color**. Refiled generates light and dark palettes from this color and saves it for future sessions. |
| Follow Caelestia | Turn on **Sync with Caelestia** in the same section to apply Caelestia’s palette and light or dark mode live. Refiled uses your saved appearance settings when the Caelestia palette is unavailable. |
| Use rounded icons | Turn on **Material Symbols Rounded Filled** under **Settings → General → Appearance**. This works with either interface style. |
| Search | Ctrl+F searches the current folder and its descendants. Ctrl+Shift+F searches the device and mounted drives. |
| Speed up global search | Enable **Index Local File Names** under **Settings → Search**. Refiled builds a local cache of file names in the background and searches removable or remote drives on demand. |
| Rename or move to Trash | Press F2 to rename a selected item or Delete to move the selection to Trash. |
| Rename several items | Select items in one local folder and press F2 or choose **Rename Selected…**. Preview text replacements or numbered names before applying them. Ctrl+Z undoes the batch. |
| Create a file or folder | Ctrl+Alt+N creates a file and Ctrl+Shift+N creates a folder. Enter confirms the name and Esc closes the dialog. |
| Navigate and inspect | Alt+Left and Alt+Right navigate history, Alt+Up goes to the parent folder, F5 or Ctrl+R refreshes, Alt+Enter opens Properties, and Ctrl+Alt+T opens a terminal in the current folder. |
| Find hidden items or bookmark a folder | Ctrl+H toggles hidden items. Ctrl+D adds the current folder to the shared GTK bookmarks. You can also drag a folder onto **Bookmarks**. |
| Manage Trash | Use **Move to Trash** in an item's context menu, and **Restore** in Trash. **Empty Trash…** in the main menu asks for confirmation. |

**Settings → General → Files and previews** controls automatic folder sizing, modification dates, per-folder views, Quick Look, scrubbing, the pocket, operation history, snapping and the miniature map. Turn off the reopen shortcut here to restore the original Ctrl+Shift+T terminal binding. List view measures visible local folders in the background. An ellipsis indicates pending work and a dash indicates unavailable details. F5 refreshes nested sizes.

Canvas state is stored separately for each folder in `${XDG_DATA_HOME:-~/.local/share}/refiled/state.json`. When that file is absent, Refiled reads the previous File Canvas state from `file-canvas/state.json` in the same data directory and uses the new path for subsequent saves. Bookmarks are shared with GNOME Files via `${XDG_CONFIG_HOME:-~/.config}/gtk-3.0/bookmarks`. GTK loads the normal user stylesheet from `gtk-4.0/gtk.css`. Interface strings use the `refiled` gettext domain and can be extracted with `xgettext --language=Rust --keyword=tr`.

Canvas and folder-preview transitions use libadwaita springs. File icons animate between the pointer, canvas, and visible file rows. Refiled follows GTK's system animation preference.

The canvas uses cached system thumbnails when present. It can also display images, video frames, PDF first pages, and embedded audio artwork. The file list and grid load video thumbnails as the files scroll into view. Folders and files without thumbnails use their usual icons.

Conversion supports common image, video and audio formats, audio extraction, and individual video frames. Image-to-PDF uses the image as a single page. PDF export can render the first page as an image or SVG, or export the whole document as text or PostScript. Install Pandoc (`pandoc-cli` on Arch, `pandoc` on Debian) for additional document and e-book formats or LibreOffice for office documents, spreadsheets and presentations. The menu shows formats supported by the installed tools.

Archive previews are read-only. Refiled uses 7-Zip and Bubblewrap to read local ZIP, 7z, RAR, TAR and related formats. Selecting an item for opening or copying unpacks it into a private runtime directory. Compressed TAR files need an initial decompression pass to read the inner TAR listing, and solid archives may need to decode a larger block to extract one file. Preview and extraction keep regular files and directories. Password-protected ZIP and 7z archives prompt when their listing or selected content requires a password. RAR availability depends on the installed 7-Zip build. Debian provides its RAR add-on as `7zip-rar`.

KDE Connect integration is off by default. Install KDE Connect and pair the devices there first. File browsing also needs SSHFS on the computer and the peer's filesystem sharing plugin with storage access granted. To send files, the peer must have its sharing plugin enabled.

Recently opened folders are cached for the current session and refreshed in the background when revisited. The optional global name index is stored in `${XDG_CACHE_HOME:-~/.cache}/refiled/name-index-v1.json`. Refiled periodically rebuilds it while indexing is enabled. Hidden subfolders are searched on demand when hidden files are shown. Local changes outside open folders can take until the next pass to appear in indexed results.

Large and remote folders display entries while they load and finish sorting after the scan. Remote files use icons for browsing. Press F5 to refresh after changing files on the connected device.

## Verify locally

Run `./scripts/test-ui.sh` for a disposable Wayland session with Cage, Python 3, D-Bus and FFmpeg. It exercises previews, file operations, preferences, tabs and canvas interactions.

Run `cargo test` for the storage, motion, file operations, and search tests. The filesystem tests create their own temporary fixtures.

1. Open a temporary folder, switch between list and grid, and navigate back and forward. Add a file from another program and check that it appears.
2. Open the canvas by dropping a folder on the left edge, arrange several items, then pan and zoom. Restart the app and reopen the directory to check the saved layout.
3. Click the folder, drag a file out of its preview, and press Ctrl+Z. Try moving a file into a folder with a conflicting name and verify both files are preserved.
4. Throw a file near a folder and check the highlight. Ctrl+click to select several items, throw the group, and use one Ctrl+Z to return the group.
5. Search for a placed item and for an item in a subfolder. Check the right pane, shared bookmarks, mounts, and Trash. Use temporary files for Trash tests.
6. Try the system, light, and dark appearance options with the usual configuration. For stock Adwaita, run `XDG_CONFIG_HOME="$(mktemp -d)" GTK_THEME=Adwaita cargo run` and repeat with `GTK_THEME=Adwaita:dark`.

## License

Refiled is available under the [MIT License](LICENSE).
