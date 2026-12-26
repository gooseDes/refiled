use super::Window;
use crate::storage::{DEFAULT_MATERIAL_SEED, Data};
use adw::prelude::*;
use gettextrs::gettext as tr;
use gtk::{gdk, gio, glib};
use material_colors::{
    color::Argb,
    scheme::{Scheme, variant::SchemeExpressive},
};
use serde::Deserialize;
use std::{cell::RefCell, collections::HashMap, fmt::Write, fs, path::Path, rc::Rc};

pub(super) struct MaterialStyle {
    data: Rc<RefCell<Data>>,
    provider: gtk::CssProvider,
    monitor: RefCell<Option<gio::FileMonitor>>,
}

impl MaterialStyle {
    pub(super) fn new(data: &Rc<RefCell<Data>>) -> Rc<Self> {
        let style = Rc::new(Self {
            data: data.clone(),
            provider: gtk::CssProvider::new(),
            monitor: RefCell::new(None),
        });
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().unwrap(),
            &style.provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        let manager = adw::StyleManager::default();
        for property in ["dark", "high-contrast"] {
            let weak = Rc::downgrade(&style);
            manager.connect_notify_local(Some(property), move |manager, _| {
                if (property == "high-contrast"
                    || manager.color_scheme() == adw::ColorScheme::Default)
                    && let Some(style) = weak.upgrade()
                {
                    style.refresh();
                }
            });
        }
        style.refresh();
        style
    }

    fn refresh(self: &Rc<Self>) {
        let data = self.data.borrow();
        let manager = adw::StyleManager::default();
        let high_contrast = manager.is_high_contrast();
        let sync = data.material_expressive && data.material_caelestia;
        let caelestia = if sync {
            let path = glib::user_state_dir().join("caelestia/scheme.json");
            if self.monitor.borrow().is_none() {
                let weak = Rc::downgrade(self);
                self.monitor.replace(watch_palette(&path, move || {
                    if let Some(style) = weak.upgrade() {
                        style.refresh();
                    }
                }));
            }
            caelestia_palette(&path, high_contrast)
        } else {
            self.monitor.take();
            None
        };
        let mut css = match caelestia {
            Some((mode, css)) => {
                manager.set_color_scheme(mode);
                css
            }
            None => {
                let mode = match data.theme.as_str() {
                    "light" => adw::ColorScheme::ForceLight,
                    "dark" => adw::ColorScheme::ForceDark,
                    _ => adw::ColorScheme::Default,
                };
                manager.set_color_scheme(mode);
                if data.material_expressive {
                    generated_palette(&data.material_seed, manager.is_dark(), high_contrast)
                } else {
                    String::new()
                }
            }
        };
        if data.material_expressive {
            if gtk::major_version() > 4 || gtk::minor_version() >= 16 {
                css.push_str(include_str!("material-colors.css"));
            }
            css.push_str(include_str!("material.css"));
        }
        self.provider.load_from_string(&css);
    }
}

fn watch_palette(path: &Path, changed: impl Fn() + 'static) -> Option<gio::FileMonitor> {
    let monitor = gio::File::for_path(path)
        .monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        .ok()?;
    monitor.connect_changed(move |_, _, _, event| {
        // In-place writes send ChangesDoneHint. Caelestia publishes by rename.
        if event != gio::FileMonitorEvent::Changed {
            changed();
        }
    });
    Some(monitor)
}

fn seed(value: &str) -> Option<Argb> {
    let rgb = value.strip_prefix('#')?;
    parse_rgb(rgb)
}

fn parse_rgb(rgb: &str) -> Option<Argb> {
    if !rgb.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let digits = (rgb.len() == 6).then(|| u32::from_str_radix(rgb, 16).ok())??;
    Some(Argb::from_u32(0xff00_0000 | digits))
}

fn define_color(css: &mut String, name: &str, color: Argb) {
    writeln!(
        css,
        "@define-color m3_{name} {};",
        color.to_hex_with_pound()
    )
    .unwrap();
}

#[derive(Deserialize)]
struct CaelestiaScheme {
    mode: String,
    colours: HashMap<String, String>,
}

fn caelestia_palette(path: &Path, high_contrast: bool) -> Option<(adw::ColorScheme, String)> {
    let scheme: CaelestiaScheme = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let mode = match scheme.mode.as_str() {
        "light" => adw::ColorScheme::ForceLight,
        "dark" => adw::ColorScheme::ForceDark,
        _ => return None,
    };
    let mut css = String::new();
    for (name, role) in [
        ("surface", "surface"),
        ("surface_lowest", "surfaceContainerLowest"),
        ("surface_low", "surfaceContainerLow"),
        ("surface_container", "surfaceContainer"),
        ("surface_high", "surfaceContainerHigh"),
        ("surface_highest", "surfaceContainerHighest"),
        ("on_surface", "onSurface"),
        ("on_surface_variant", "onSurfaceVariant"),
        ("primary", "primary"),
        ("on_primary", "onPrimary"),
        ("primary_container", "primaryContainer"),
        ("on_primary_container", "onPrimaryContainer"),
        ("secondary_container", "secondaryContainer"),
        ("on_secondary_container", "onSecondaryContainer"),
        ("tertiary_container", "tertiaryContainer"),
        ("on_tertiary_container", "onTertiaryContainer"),
        (
            "outline_variant",
            if high_contrast {
                "outline"
            } else {
                "outlineVariant"
            },
        ),
    ] {
        let hex = scheme.colours.get(role)?;
        define_color(&mut css, name, parse_rgb(hex)?);
    }
    Some((mode, css))
}

fn generated_palette(value: &str, dark: bool, high_contrast: bool) -> String {
    let seed =
        seed(value).unwrap_or_else(|| DEFAULT_MATERIAL_SEED.parse().expect("valid default seed"));
    let contrast = high_contrast.then_some(1.0);
    let scheme = Scheme::from(SchemeExpressive::new(seed.into(), dark, contrast).scheme);
    let mut css = String::new();
    for (name, color) in [
        ("surface", scheme.surface),
        ("surface_lowest", scheme.surface_container_lowest),
        ("surface_low", scheme.surface_container_low),
        ("surface_container", scheme.surface_container),
        ("surface_high", scheme.surface_container_high),
        ("surface_highest", scheme.surface_container_highest),
        ("on_surface", scheme.on_surface),
        ("on_surface_variant", scheme.on_surface_variant),
        ("primary", scheme.primary),
        ("on_primary", scheme.on_primary),
        ("primary_container", scheme.primary_container),
        ("on_primary_container", scheme.on_primary_container),
        ("secondary_container", scheme.secondary_container),
        ("on_secondary_container", scheme.on_secondary_container),
        ("tertiary_container", scheme.tertiary_container),
        ("on_tertiary_container", scheme.on_tertiary_container),
        (
            "outline_variant",
            if high_contrast {
                scheme.outline
            } else {
                scheme.outline_variant
            },
        ),
    ] {
        define_color(&mut css, name, color);
    }
    css
}

impl Window {
    pub(super) fn setup_material(&self, window: &adw::ApplicationWindow) {
        let style = gio::SimpleAction::new_stateful(
            "material-expressive",
            None,
            &self.data.borrow().material_expressive.to_variant(),
        );
        let weak = self.weak.clone();
        style.connect_change_state(move |action, value| {
            if let (Some(state), Some(value)) = (weak.upgrade(), value)
                && let Some(enabled) = value.get::<bool>()
            {
                state.data.borrow_mut().material_expressive = enabled;
                state.apply_material(action, value);
            }
        });
        window.add_action(&style);

        let sync = gio::SimpleAction::new_stateful(
            "material-caelestia",
            None,
            &self.data.borrow().material_caelestia.to_variant(),
        );
        let weak = self.weak.clone();
        sync.connect_change_state(move |action, value| {
            if let (Some(state), Some(value)) = (weak.upgrade(), value)
                && let Some(enabled) = value.get::<bool>()
            {
                state.data.borrow_mut().material_caelestia = enabled;
                state.apply_material(action, value);
            }
        });
        window.add_action(&sync);

        let stored = self.data.borrow().material_seed.clone();
        let initial = seed(&stored).map_or_else(
            || DEFAULT_MATERIAL_SEED.into(),
            |color| color.to_hex_with_pound(),
        );
        let color = gio::SimpleAction::new_stateful(
            "material-seed",
            Some(glib::VariantTy::STRING),
            &initial.to_variant(),
        );
        let weak = self.weak.clone();
        color.connect_activate(move |action, value| {
            if let (Some(state), Some(value)) = (weak.upgrade(), value)
                && let Some(color) = value.str().and_then(seed)
            {
                let color = color.to_hex_with_pound();
                if state.data.borrow().material_seed != color {
                    state.data.borrow_mut().material_seed.clone_from(&color);
                    state.apply_material(action, &color.to_variant());
                }
            }
        });
        window.add_action(&color);
    }

    pub(super) fn apply_material(&self, action: &gio::SimpleAction, value: &glib::Variant) {
        if let Some(style) = self.session.material_style.get() {
            style.refresh();
        }
        self.sync_preference_action(action.name().as_str(), value);
        self.schedule_data_save();
    }
}

pub(super) fn seed_row(window: &adw::ApplicationWindow) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(tr("Palette Color"))
        .subtitle(tr("Generate the Material palette from this color."))
        .build();
    let color = window
        .lookup_action("material-seed")
        .expect("registered palette action");
    let picker = gtk::ColorDialogButton::builder()
        .dialog(
            &gtk::ColorDialog::builder()
                .title(tr("Choose Palette Color"))
                .with_alpha(false)
                .build(),
        )
        .valign(gtk::Align::Center)
        .tooltip_text(tr("Choose Palette Color"))
        .build();
    color
        .bind_property("state", &picker, "rgba")
        .transform_to(|_, value: glib::Variant| {
            value.str().and_then(|hex| gdk::RGBA::parse(hex).ok())
        })
        .sync_create()
        .build();
    let select_color = color.clone();
    picker.connect_rgba_notify(move |picker| {
        let rgba = picker.rgba();
        let component = |value: f32| (value * 255.0).round() as u8;
        let hex = Argb::new(
            255,
            component(rgba.red()),
            component(rgba.green()),
            component(rgba.blue()),
        )
        .to_hex_with_pound();
        if select_color.state().as_ref().and_then(glib::Variant::str) != Some(&hex) {
            select_color.activate(Some(&hex.to_variant()));
        }
    });
    let reset = gtk::Button::with_label(&tr("Reset"));
    reset.set_valign(gtk::Align::Center);
    reset.add_css_class("flat");
    let default = seed(DEFAULT_MATERIAL_SEED);
    color
        .bind_property("state", &reset, "sensitive")
        .transform_to(move |_, value: glib::Variant| Some(value.str().and_then(seed) != default))
        .sync_create()
        .build();
    reset.connect_clicked(move |_| color.activate(Some(&DEFAULT_MATERIAL_SEED.to_variant())));
    row.add_suffix(&reset);
    row.add_suffix(&picker);
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_channel::mpsc;
    use futures_util::{StreamExt, future};
    use std::time::Duration;

    #[test]
    fn follows_atomic_palette_replacements() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("scheme.json");
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let (updates, mut changes) = mpsc::unbounded();
                    let observed_path = path.clone();
                    let _monitor = watch_palette(&path, move || {
                        if let Some(palette) = caelestia_palette(&observed_path, false) {
                            let _ = updates.unbounded_send(palette);
                        }
                    })
                    .unwrap();
                    let colours: HashMap<_, _> = [
                        "surface",
                        "surfaceContainerLowest",
                        "surfaceContainerLow",
                        "surfaceContainer",
                        "surfaceContainerHigh",
                        "surfaceContainerHighest",
                        "onSurface",
                        "onSurfaceVariant",
                        "onPrimary",
                        "primaryContainer",
                        "onPrimaryContainer",
                        "secondaryContainer",
                        "onSecondaryContainer",
                        "tertiaryContainer",
                        "onTertiaryContainer",
                        "outlineVariant",
                    ]
                    .into_iter()
                    .map(|role| (role, "123456"))
                    .collect();
                    for (mode, primary, expected) in [
                        ("dark", "9bd0cc", adw::ColorScheme::ForceDark),
                        ("light", "336764", adw::ColorScheme::ForceLight),
                    ] {
                        let mut colours = colours.clone();
                        colours.insert("primary", primary);
                        let scheme = serde_json::json!({ "mode": mode, "colours": colours });
                        let temporary = path.with_extension("tmp");
                        fs::write(&temporary, scheme.to_string()).unwrap();
                        fs::rename(&temporary, &path).unwrap();
                        let changed = async {
                            while let Some((mode, css)) = changes.next().await {
                                if mode == expected {
                                    assert!(css.contains(&format!(
                                        "@define-color m3_primary #{primary};"
                                    )));
                                    break;
                                }
                            }
                        };
                        assert!(matches!(
                            future::select(
                                Box::pin(changed),
                                glib::timeout_future(Duration::from_secs(3))
                            )
                            .await,
                            future::Either::Left(_)
                        ));
                    }
                })
            })
            .unwrap();
    }
}
