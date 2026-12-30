use super::{Window, icon_button};
use adw::prelude::*;
use gettextrs::{gettext as tr, ngettext};
use gtk::{gio, glib};

const INFO: &str = "standard::type,standard::is-symlink,standard::display-name,standard::content-type,standard::fast-content-type,standard::icon,standard::size,time::modified,time::created,access::can-read,access::can-write,owner::user,owner::group,unix::mode";

fn date_row(title: &str) -> (gtk::Box, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 3);
    row.add_css_class("property-date");
    row.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    let value = gtk::Label::builder().xalign(0.0).selectable(true).build();
    row.append(&value);
    row.set_visible(false);
    (row, value)
}

fn populate_date(row: &gtk::Box, label: &gtk::Label, date: Option<glib::DateTime>) {
    if let Some(date) = date
        && let Ok(local) = date.to_local()
        && let Ok(value) = local.format("%x, %X")
    {
        label.set_label(&value);
        row.set_visible(true);
    }
}

impl Window {
    pub fn show_properties(&self, file: gio::File) {
        let Some(parent) = self.window.upgrade() else {
            return;
        };
        let dialog = adw::Dialog::builder()
            .title(tr("Properties"))
            .content_width(470)
            .content_height(620)
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .title_widget(&gtk::Box::builder().visible(false).build())
            .build();
        header.add_css_class("flat");
        let star = gtk::ToggleButton::builder()
            .icon_name("non-starred-symbolic")
            .tooltip_text(tr("Bookmark this folder"))
            .visible(false)
            .css_classes(["flat"])
            .build();
        header.pack_start(&star);
        let open = icon_button("go-jump-symbolic", &tr("Open"));
        open.add_css_class("flat");
        open.set_visible(false);
        header.pack_end(&open);
        let open_new = icon_button("window-new-symbolic", &tr("Open in New Window"));
        open_new.add_css_class("flat");
        open_new.set_visible(false);
        header.pack_end(&open_new);

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&header);
        let sheet = gtk::Box::new(gtk::Orientation::Vertical, 10);
        sheet.add_css_class("properties-sheet");
        let scroller = self.scroller(&sheet);
        body.append(&scroller);
        dialog.set_child(Some(&body));

        let icon = gtk::Image::from_icon_name("text-x-generic");
        icon.set_pixel_size(80);
        icon.add_css_class("property-icon");
        icon.set_halign(gtk::Align::Center);
        sheet.append(&icon);
        let title = gtk::Label::builder()
            .label(file.parse_name())
            .css_classes(["title-2"])
            .wrap(true)
            .build();
        sheet.append(&title);
        let summary = gtk::Label::builder()
            .label(tr("Calculating…"))
            .wrap(true)
            .build();
        sheet.append(&summary);
        let spinner = gtk::Spinner::builder()
            .halign(gtk::Align::Center)
            .spinning(true)
            .build();
        sheet.append(&spinner);
        let free = gtk::Label::builder()
            .css_classes(["caption", "dim-label"])
            .visible(false)
            .build();
        sheet.append(&free);
        let details = gtk::Box::new(gtk::Orientation::Vertical, 8);
        details.set_margin_top(12);
        sheet.append(&details);
        let (modified_row, modified) = date_row(&tr("Modified"));
        let (created_row, created) = date_row(&tr("Created"));
        details.append(&modified_row);
        details.append(&created_row);
        let permissions = adw::ExpanderRow::builder()
            .title(tr("Permissions"))
            .visible(false)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        list.append(&permissions);
        details.append(&list);

        let weak = self.weak.clone();
        let bookmark = file.clone();
        star.connect_clicked(move |button| {
            if let Some(state) = weak.upgrade() {
                button.set_icon_name(if button.is_active() {
                    "starred-symbolic"
                } else {
                    "non-starred-symbolic"
                });
                state.modify_bookmark(bookmark.clone(), !button.is_active());
            }
        });
        let weak = self.weak.clone();
        let dialog_ref = dialog.downgrade();
        let archive = self.archive_for(&file);
        let task = glib::spawn_future_local(async move {
            let result = if let Some(archive) = &archive {
                archive.entry(&file).map(|entry| entry.info).ok_or_else(|| {
                    glib::Error::new(
                        gio::IOErrorEnum::NotFound,
                        &tr("Item not found in the archive."),
                    )
                })
            } else {
                file.query_info_future(INFO, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
                    .await
            };
            let info = match result {
                Ok(info) => info,
                Err(error) => {
                    spinner.set_visible(false);
                    summary.set_label(&error.to_string());
                    return;
                }
            };
            let directory = info.file_type() == gio::FileType::Directory;
            title.set_label(&info.display_name());
            if let Some(gicon) = directory
                .then(|| crate::files::special_folder_icon(&file, false))
                .flatten()
                .or_else(|| info.icon())
            {
                icon.set_from_gicon(&gicon);
            }
            populate_date(&modified_row, &modified, info.modification_date_time());
            populate_date(&created_row, &created, info.creation_date_time());
            let mode_row = populate_permissions(&permissions, &info, directory);
            open.set_visible(true);
            let entry = crate::files::Entry {
                file: file.clone(),
                info: info.clone(),
            };
            if let Some(mode_row) = mode_row
                && let Some(state) = weak.upgrade()
                && let Some(row) = state.executable_switch(&entry, &mode_row)
            {
                list.prepend(&row);
            }
            if !file.has_uri_scheme("trash") && (directory || super::archive::supported(&entry))
                || file.uri() == "trash:///"
            {
                open_new.set_visible(true);
                let weak = weak.clone();
                let dialog_ref = dialog_ref.clone();
                let entry = entry.clone();
                open_new.connect_clicked(move |_| {
                    if let Some(dialog) = dialog_ref.upgrade() {
                        dialog.close();
                    }
                    if let Some(state) = weak.upgrade() {
                        state.open_entry_in_new_window(&entry);
                    }
                });
            }
            let media_type = entry.content_type().filter(|mime| {
                ["image/", "video/", "audio/"]
                    .iter()
                    .any(|prefix| mime.starts_with(prefix))
                    && super::preview::available(&entry)
                    && archive.is_none()
                    && weak
                        .upgrade()
                        .is_some_and(|state| !state.uses_remote_storage(&file))
            });
            open.connect_clicked(move |_| {
                if let Some(dialog) = dialog_ref.upgrade() {
                    dialog.close();
                }
                if let Some(state) = weak.upgrade() {
                    state.open_entry(&entry);
                }
            });

            if directory && archive.is_none() && !file.uri().starts_with("trash:") {
                if super::places::has_bookmark(&file).await {
                    star.set_active(true);
                    star.set_icon_name("starred-symbolic");
                }
                star.set_visible(true);
            }
            if archive.is_none()
                && let Ok(info) = file
                    .query_filesystem_info_future("filesystem::free", glib::Priority::LOW)
                    .await
                && info.has_attribute("filesystem::free")
            {
                let size = glib::format_size(info.attribute_uint64("filesystem::free"));
                free.set_label(&tr("{} free").replace("{}", &size));
                free.set_visible(true);
            }

            if directory {
                let (count, size) = if let Some(archive) = archive {
                    archive.folder_stats(&file).await
                } else {
                    measure(file.clone(), false).await.unwrap_or_default()
                };
                let size = glib::format_size(size);
                let format = ngettext(
                    "{count} item, totalling {size}",
                    "{count} items, totalling {size}",
                    count.min(u32::MAX as u64) as u32,
                );
                summary.set_label(
                    &format
                        .replace("{count}", &count.to_string())
                        .replace("{size}", &size),
                );
            } else {
                summary.set_label(&glib::format_size(info.size().max(0) as u64));
            }
            spinner.set_visible(false);
            if let Some(mime) = media_type
                && let Some(data) = super::media::probe(&file).await
            {
                let rows = super::media::details(&data, mime.starts_with("image/"));
                if !rows.is_empty() {
                    let group = gtk::ListBox::builder()
                        .selection_mode(gtk::SelectionMode::None)
                        .css_classes(["boxed-list"])
                        .build();
                    for (title, value) in rows {
                        let row = adw::ActionRow::builder().title(title).build();
                        row.add_suffix(
                            &gtk::Label::builder()
                                .label(value)
                                .selectable(true)
                                .css_classes(["numeric", "dim-label"])
                                .build(),
                        );
                        group.append(&row);
                    }
                    details.prepend(&group);
                }
            }
        });
        dialog.connect_closed(move |_| task.abort());
        dialog.present(Some(&parent));
    }
}

fn populate_permissions(
    row: &adw::ExpanderRow,
    info: &gio::FileInfo,
    directory: bool,
) -> Option<adw::ActionRow> {
    let readable = info.boolean("access::can-read");
    let writable = info.boolean("access::can-write");
    let description = match (readable, writable, directory) {
        (_, true, true) => tr("Create and Delete Files"),
        (true, true, false) => tr("Read and Write"),
        (true, false, _) => tr("Read Only"),
        (false, true, false) => tr("Write Only"),
        _ => tr("No Access"),
    };
    row.set_subtitle(&description);
    for (attribute, name) in [("owner::user", tr("Owner")), ("owner::group", tr("Group"))] {
        if let Some(value) = info.attribute_string(attribute) {
            row.add_row(
                &adw::ActionRow::builder()
                    .title(name)
                    .subtitle(value)
                    .build(),
            );
        }
    }
    row.set_visible(true);
    let mode = info.has_attribute("unix::mode").then(|| {
        adw::ActionRow::builder()
            .title(tr("Mode"))
            .subtitle(format!(
                "{:04o}",
                info.attribute_uint32("unix::mode") & 0o7777
            ))
            .build()
    });
    if let Some(mode) = &mode {
        row.add_row(mode);
    }
    mode
}

pub(super) async fn measure(folder: gio::File, strict: bool) -> Option<(u64, u64)> {
    let (mut count, mut size) = (0u64, 0u64);
    let mut pending = vec![folder];
    while let Some(folder) = pending.pop() {
        let Ok(children) = folder
            .enumerate_children_future(
                "standard::name,standard::type,standard::size",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                glib::Priority::LOW,
            )
            .await
        else {
            if strict {
                return None;
            }
            continue;
        };
        loop {
            let Ok(batch) = children.next_files_future(128, glib::Priority::LOW).await else {
                if strict {
                    return None;
                }
                break;
            };
            if batch.is_empty() {
                break;
            }
            count += batch.len() as u64;
            for info in batch {
                if info.file_type() == gio::FileType::Directory {
                    pending.push(children.child(&info));
                } else {
                    size = size.saturating_add(info.size().max(0) as u64);
                }
            }
        }
    }
    Some((count, size))
}
