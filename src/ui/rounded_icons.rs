use super::Window;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib, graphene, prelude::*};
use std::{fs, io};
use tempfile::TempDir;

const THEME: &str = "Refiled-Material-Symbols";

// Map standard Linux icon names to the bundled Google Material Symbols.
macro_rules! symbol {
    ($name:literal, $($alias:literal),+ $(,)?) => {
        (include_bytes!(concat!("../../data/material-symbols/", $name, ".svg")), &[$($alias),+])
    };
}

const SYMBOLS: &[(&[u8], &[&str])] = &[
    symbol!("search", "system-search", "edit-find"),
    symbol!("menu", "open-menu"),
    symbol!("more_horiz", "view-more"),
    symbol!("arrow_back", "go-previous", "go-next-rtl"),
    symbol!("arrow_forward", "go-next", "go-previous-rtl", "go-jump"),
    symbol!("arrow_upward", "go-up", "view-sort-ascending"),
    symbol!("grid_view", "view-grid"),
    symbol!("view_list", "view-list"),
    symbol!("arrow_downward", "view-sort-descending"),
    symbol!("dock_to_right", "view-dual"),
    symbol!("folder_managed", "folder-saved-search", "folder-remote"),
    symbol!("error", "dialog-error"),
    symbol!("warning", "dialog-warning"),
    symbol!("info", "dialog-information"),
    symbol!("help", "dialog-question", "help-about", "help-browser"),
    symbol!("folder", "folder", "inode-directory"),
    symbol!("home", "user-home", "go-home"),
    symbol!("desktop_windows", "user-desktop", "computer"),
    symbol!("folder_copy", "folder-documents"),
    symbol!("download_for_offline", "folder-download"),
    symbol!("folder_special", "folder-templates"),
    symbol!("folder_shared", "folder-publicshare"),
    symbol!("audio_file", "folder-music"),
    symbol!("photo_library", "folder-pictures"),
    symbol!("video_library", "folder-videos"),
    symbol!("delete", "user-trash"),
    symbol!("delete_forever", "user-trash-full"),
    symbol!(
        "hard_drive",
        "drive-harddisk",
        "drive-harddisk-usb",
        "drive-harddisk-system",
        "drive-removable-media",
        "drive-removable-media-usb",
        "media-flash",
        "media-flash-sd",
        "drive-multidisk"
    ),
    symbol!(
        "disc_full",
        "media-optical",
        "media-optical-cd",
        "media-optical-dvd"
    ),
    symbol!(
        "lan",
        "network-workgroup",
        "network-server",
        "network-wired",
        "folder-network"
    ),
    symbol!("wifi", "network-wireless"),
    symbol!("smartphone", "phone"),
    symbol!("eject", "media-eject"),
    symbol!("fit_screen", "zoom-fit-best"),
    symbol!("add", "zoom-in", "list-add", "document-new", "folder-new"),
    symbol!("remove", "zoom-out", "list-remove", "window-minimize"),
    symbol!("close", "window-close", "process-stop"),
    symbol!("backspace", "edit-clear"),
    symbol!("settings", "preferences-system", "applications-system"),
    symbol!("star", "starred"),
    symbol!("star_border", "non-starred"),
    symbol!("open_in_new", "window-new", "document-open"),
    symbol!("content_cut", "edit-cut"),
    symbol!("content_copy", "edit-copy"),
    symbol!("content_paste", "edit-paste"),
    symbol!("edit", "document-edit", "edit-rename"),
    symbol!("undo", "edit-undo"),
    symbol!("visibility", "view-reveal"),
    symbol!("check", "object-select", "emblem-ok"),
    symbol!("check_box", "checkbox-checked"),
    symbol!("expand_more", "pan-down"),
    symbol!("chevron_left", "pan-start"),
    symbol!("chevron_right", "pan-end"),
    symbol!("expand_less", "pan-up"),
    symbol!("refresh", "view-refresh"),
    symbol!(
        "description",
        "text-x-generic",
        "text-plain",
        "text-markdown",
        "text-x-log",
        "application-rtf"
    ),
    symbol!(
        "article",
        "x-office-document",
        "application-msword",
        "application-vnd-openxmlformats-officedocument-wordprocessingml-document",
        "application-vnd-oasis-opendocument-text"
    ),
    symbol!("picture_as_pdf", "application-pdf"),
    symbol!(
        "table_chart",
        "x-office-spreadsheet",
        "application-vnd-ms-excel",
        "application-vnd-openxmlformats-officedocument-spreadsheetml-sheet",
        "text-csv",
        "application-vnd-oasis-opendocument-spreadsheet"
    ),
    symbol!(
        "co_present",
        "x-office-presentation",
        "application-vnd-ms-powerpoint",
        "application-vnd-openxmlformats-officedocument-presentationml-presentation",
        "application-vnd-oasis-opendocument-presentation"
    ),
    symbol!(
        "image",
        "image-x-generic",
        "image-png",
        "image-jpeg",
        "image-webp",
        "image-bmp",
        "image-avif",
        "image-tiff",
        "image-gif",
        "image-svg+xml",
        "image-heif",
        "image-heic"
    ),
    symbol!(
        "movie",
        "video-x-generic",
        "video-mp4",
        "video-webm",
        "video-mpeg",
        "video-quicktime",
        "video-x-matroska",
        "video-x-msvideo"
    ),
    symbol!(
        "music_note",
        "audio-x-generic",
        "audio-mpeg",
        "audio-flac",
        "audio-wav",
        "audio-x-wav",
        "audio-ogg",
        "audio-x-vorbis+ogg",
        "audio-opus",
        "audio-aac",
        "audio-mp4",
        "audio-x-m4a"
    ),
    symbol!(
        "folder_zip",
        "package-x-generic",
        "application-x-archive",
        "application-zip",
        "application-x-7z-compressed",
        "application-x-rar",
        "application-vnd-rar",
        "application-x-tar",
        "application-gzip",
        "application-x-gzip",
        "application-x-compressed-tar",
        "application-x-xz-compressed-tar",
        "application-x-xz",
        "application-x-bzip-compressed-tar",
        "application-x-bzip2",
        "application-zstd"
    ),
    symbol!(
        "code",
        "text-x-script",
        "text-x-rust",
        "text-x-python",
        "text-x-shellscript",
        "text-x-csrc",
        "text-x-c++src",
        "text-x-makefile",
        "text-html",
        "text-css",
        "text-javascript",
        "application-javascript",
        "application-json",
        "application-xml",
        "text-xml",
        "text-x-toml",
        "application-toml",
        "application-x-yaml"
    ),
    symbol!(
        "terminal",
        "application-x-executable",
        "application-x-shellscript",
        "utilities-terminal"
    ),
    symbol!(
        "deployed_code",
        "application-x-deb",
        "application-x-rpm",
        "application-x-iso9660-image",
        "application-x-raw-disk-image"
    ),
    symbol!(
        "draft",
        "application-octet-stream",
        "unknown",
        "text-x-generic-template"
    ),
    symbol!(
        "font_download",
        "font-x-generic",
        "font-ttf",
        "font-otf",
        "application-font-woff",
        "font-woff",
        "font-woff2"
    ),
    symbol!(
        "database",
        "application-vnd.sqlite3",
        "application-x-sqlite3"
    ),
    symbol!("link", "emblem-symbolic-link"),
    symbol!("image_not_supported", "image-missing"),
];

/// Loads a GTK icon theme inside this process. GTK updates existing images when it
/// changes and resolves unlisted icons through the desktop theme.
pub(super) struct RoundedIcons {
    directory: TempDir,
    display: gdk::Display,
    css: gtk::CssProvider,
}

impl RoundedIcons {
    fn enable(display: &gdk::Display) -> io::Result<Self> {
        let settings = gtk::Settings::for_display(display);
        let directory = tempfile::Builder::new()
            .prefix("refiled-icons-")
            .tempdir()?;
        let root = directory.path().join(THEME);
        let icons = root.join("scalable");
        fs::create_dir_all(&icons)?;
        for &(svg, aliases) in SYMBOLS {
            for alias in aliases {
                let name = if let Some(directionless) = alias.strip_suffix("-rtl") {
                    format!("{directionless}-symbolic-rtl.svg")
                } else {
                    format!("{alias}-symbolic.svg")
                };
                fs::write(icons.join(name), svg)?;
            }
        }
        let base = settings
            .gtk_icon_theme_name()
            .unwrap_or_else(|| "Adwaita".into());
        fs::write(
            root.join("index.theme"),
            format!(
                "[Icon Theme]\nName=Material Symbols Rounded Filled\nInherits={base}\n\
                 Directories=scalable\n\n[scalable]\nSize=24\nType=Scalable\nMinSize=8\nMaxSize=512\n"
            ),
        )?;

        let css = gtk::CssProvider::new();
        css.load_from_string("image { -gtk-icon-style: symbolic; }");
        gtk::style_context_add_provider_for_display(
            display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk::IconTheme::for_display(display).add_search_path(directory.path());
        settings.set_gtk_icon_theme_name(Some(THEME));
        Ok(Self {
            directory,
            display: display.clone(),
            css,
        })
    }
}

impl Drop for RoundedIcons {
    fn drop(&mut self) {
        gtk::Settings::for_display(&self.display).reset_property("gtk-icon-theme-name");
        gtk::style_context_remove_provider_for_display(&self.display, &self.css);
        let icons = gtk::IconTheme::for_display(&self.display);
        let paths = icons.search_path();
        let paths: Vec<_> = paths
            .iter()
            .map(|path| path.as_path())
            .filter(|path| *path != self.directory.path())
            .collect();
        icons.set_search_path(&paths);
    }
}

impl Window {
    pub(super) fn setup_rounded_icons(&self, window: &adw::ApplicationWindow) {
        let enabled = self.data.borrow().rounded_icons;
        let enabled = self.set_rounded_icons(window, enabled) && enabled;
        let action = gio::SimpleAction::new_stateful("rounded-icons", None, &enabled.to_variant());
        let weak = self.weak.clone();
        action.connect_change_state(move |action, value| {
            if let (Some(state), Some(enabled)) =
                (weak.upgrade(), value.and_then(glib::Variant::get::<bool>))
                && let Some(window) = state.window.upgrade()
            {
                if state.set_rounded_icons(&window, enabled) {
                    state.data.borrow_mut().rounded_icons = enabled;
                    state.sync_preference_action(action.name().as_str(), &enabled.to_variant());
                    state.schedule_data_save();
                } else {
                    action.notify("state");
                }
            }
        });
        window.add_action(&action);
    }

    fn set_rounded_icons(&self, window: &adw::ApplicationWindow, enabled: bool) -> bool {
        let mut active = self.session.rounded_icons.borrow_mut();
        if enabled && active.is_none() {
            match RoundedIcons::enable(&WidgetExt::display(window)) {
                Ok(theme) => *active = Some(theme),
                Err(error) => {
                    self.data.borrow_mut().rounded_icons = false;
                    self.toast(&format!(
                        "{} {}",
                        tr("Could not load Material Symbols."),
                        glib::markup_escape_text(&error.to_string()),
                    ));
                    return false;
                }
            }
        } else if !enabled {
            active.take();
        }
        true
    }
}

pub(super) fn drag_icon(
    widget: &impl IsA<gtk::Widget>,
    icon: &gio::Icon,
    size: i32,
) -> gdk::Paintable {
    let display = widget.display();
    let rounded = gtk::Settings::for_display(&display)
        .gtk_icon_theme_name()
        .as_deref()
        == Some(THEME);
    let flags = if rounded {
        gtk::IconLookupFlags::FORCE_SYMBOLIC
    } else {
        gtk::IconLookupFlags::empty()
    };
    let picture = gtk::IconTheme::for_display(&display).lookup_by_gicon(
        icon,
        size,
        widget.scale_factor(),
        widget.direction(),
        flags,
    );
    if rounded && picture.is_symbolic() {
        let snapshot = gtk::Snapshot::new();
        picture.snapshot_symbolic(
            &snapshot,
            f64::from(size),
            f64::from(size),
            &[widget.color()],
        );
        let bounds = graphene::Size::new(size as f32, size as f32);
        if let Some(paintable) = snapshot.to_paintable(Some(&bounds)) {
            return paintable;
        }
    }
    picture.upcast()
}
