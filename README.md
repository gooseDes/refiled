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
sudo pacman -U ./refiled-bin-0.2.0-1-x86_64.pkg.tar.zst
```

**Debian 13 (amd64)**

Download the `.deb` from [GitHub Releases](https://github.com/gooseDes/refiled/releases/latest) and use its filename.

```sh
sudo apt install ./refiled_0.2.0-1_amd64.deb
```

Launch **Refiled** from the application menu, or run `refiled /path/to/folder`.

## Build the packages

Each native package is built on its target distribution. Use Rust 1.92 or newer for builds from source.

**Arch Linux**

```sh
sudo pacman -S --needed base-devel rust gtk4 libadwaita gettext gvfs ffmpeg poppler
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

Update the version in `Cargo.toml` and refresh `Cargo.lock`. Commit the changes and push a matching tag such as `v0.2.0`. [GitHub Actions](https://github.com/gooseDes/refiled/actions/workflows/release.yml) tests both builds and package installations. When both jobs pass for a tag, Actions publishes the two packages and their checksums to GitHub Releases. It then downloads the published Arch package, checks its SHA-256, and signs the package and indexes for the Pacman repository on the `pacman` branch.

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
| Open the canvas | Use the toolbar toggle, or drop a folder at the left edge of the file pane while the canvas is closed. |
| Place or unplace an item | Drag it between the canvas and the file pane. |
| Move the camera | Drag the background. Use Ctrl+scroll to zoom and **Show all canvas items** to fit the layout. |
| Select files | Ctrl+A selects items in the focused pane. On the canvas, Ctrl+click toggles an item and Shift+drag selects a rectangle. |
| Use the file clipboard | Ctrl+C copies, Ctrl+X marks items to move, and Ctrl+V pastes into the open folder. |
| Use folder commands | Right-click the background to create a file or folder, open a terminal, paste, or show properties. |
| Keep notes | Right-click the canvas background to create a note. Double-click a note to edit it. |
| Convert a local file | Right-click a supported file and choose **Convert To…**. Refiled saves the result beside the source with a unique name. |
| Inspect a folder | Click for a scrollable preview, double-click to enter, or press Esc to dismiss the preview. Drag an item from the preview to move it up into the current folder. |
| Move items on disk | Drop or throw an item or selection toward a highlighted folder. Click a flying item to stop it. Ctrl+Z undoes the last group of moves. |
| Edit the path | Click the empty part of the path bar or press Ctrl+L. Use the arrow keys to pick a suggestion, Tab to complete it, Enter to open the location, or Esc to leave the editor. |
| Search | Ctrl+F searches the current folder and its descendants. Ctrl+Shift+F searches the device and mounted drives. |
| Rename or move to Trash | Press F2 to rename a selected item or Delete to move the selection to Trash. |
| Create a file or folder | Ctrl+Alt+N creates a file and Ctrl+Shift+N creates a folder. Enter confirms the name and Esc closes the dialog. |
| Navigate and inspect | Alt+Left and Alt+Right navigate history, Alt+Up goes to the parent folder, F5 or Ctrl+R refreshes, Alt+Enter opens Properties, and Ctrl+Shift+T opens a terminal. |
| Find hidden items or bookmark a folder | Ctrl+H toggles hidden items. Ctrl+D adds the current folder to the shared GTK bookmarks. You can also drag a folder onto **Bookmarks**. |
| Manage Trash | Use **Move to Trash** in an item's context menu, and **Restore** in Trash. **Empty Trash…** in the main menu asks for confirmation. |

Canvas state is stored separately for each folder in `${XDG_DATA_HOME:-~/.local/share}/refiled/state.json`. When that file is absent, Refiled reads the previous File Canvas state from `file-canvas/state.json` in the same data directory and uses the new path for subsequent saves. Bookmarks are shared with GNOME Files via `${XDG_CONFIG_HOME:-~/.config}/gtk-3.0/bookmarks`. GTK loads the normal user stylesheet from `gtk-4.0/gtk.css`. Interface strings use the `refiled` gettext domain and can be extracted with `xgettext --language=Rust --keyword=tr`.

Canvas and folder-preview transitions use libadwaita springs. File icons animate between the pointer, canvas, and visible file rows. Refiled follows GTK's system animation preference.

The canvas uses cached system thumbnails when present. It can also display images, video frames, PDF first pages, and embedded audio artwork. Folders and files without thumbnails use their usual icons.

Conversion supports common image, video and audio formats, audio extraction, and individual video frames. Image-to-PDF uses the image as a single page. PDF export can render the first page as an image or SVG, or export the whole document as text or PostScript. Install Pandoc (`pandoc-cli` on Arch, `pandoc` on Debian) for additional document and e-book formats or LibreOffice for office documents, spreadsheets and presentations. The menu shows formats supported by the installed tools.

## Verify locally

Run `cargo test` for the storage, motion, file operations, and search tests. The filesystem tests create their own temporary fixtures.

1. Open a temporary folder, switch between list and grid, and navigate back and forward. Add a file from another program and check that it appears.
2. Open the canvas by dropping a folder on the left edge, arrange several items, then pan and zoom. Restart the app and reopen the directory to check the saved layout.
3. Click the folder, drag a file out of its preview, and press Ctrl+Z. Try moving a file into a folder with a conflicting name and verify both files are preserved.
4. Throw a file near a folder and check the highlight. Ctrl+click to select several items, throw the group, and use one Ctrl+Z to return the group.
5. Search for a placed item and for an item in a subfolder. Check the right pane, shared bookmarks, mounts, and Trash. Use temporary files for Trash tests.
6. Try the system, light, and dark appearance options with the usual configuration. For stock Adwaita, run `XDG_CONFIG_HOME="$(mktemp -d)" GTK_THEME=Adwaita cargo run` and repeat with `GTK_THEME=Adwaita:dark`.

## License

Refiled is available under the [MIT License](LICENSE).
