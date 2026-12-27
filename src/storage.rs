use gtk::glib;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub const DEFAULT_MATERIAL_SEED: &str = "#7457c5";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn plus(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
    pub fn minus(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
    pub fn scale(self, factor: f64) -> Self {
        Self::new(self.x * factor, self.y * factor)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub position: Point,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Zone {
    pub start: Point,
    pub size: Point,
    pub name: String,
    pub color: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub zones: Vec<Zone>,
    pub pins: std::collections::BTreeSet<String>,
    pub stacks: Vec<Vec<String>>,
    pub open: bool,
    pub zoom: f64,
    pub camera: Point,
    pub positions: BTreeMap<String, Point>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            zones: Vec::new(),
            pins: Default::default(),
            stacks: Vec::new(),
            open: false,
            zoom: 1.0,
            camera: Point::default(),
            positions: BTreeMap::new(),
            notes: Vec::new(),
        }
    }
}

impl Layout {
    pub fn prune_groups(&mut self) -> bool {
        let mut changed = false;
        self.pins.retain(|uri| {
            let keep = self.positions.contains_key(uri);
            changed |= !keep;
            keep
        });
        self.stacks.retain_mut(|group| {
            let len = group.len();
            group.retain(|uri| self.positions.contains_key(uri));
            changed |= group.len() != len || group.len() < 2;
            group.len() >= 2
        });
        changed
    }

    pub fn world(&self, screen: Point) -> Point {
        screen.minus(self.camera).scale(self.zoom.recip())
    }

    pub fn screen(&self, world: Point) -> Point {
        world.scale(self.zoom).plus(self.camera)
    }

    pub fn zoom_at(&mut self, screen: Point, zoom: f64) {
        let world = self.world(screen);
        self.zoom = zoom.clamp(self.zoom.min(0.18), 2.5);
        self.camera = screen.minus(world.scale(self.zoom));
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub folders: BTreeMap<String, Layout>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub folder_sorts: BTreeMap<String, crate::files::SortOrder>,
    pub tags: BTreeMap<String, u8>,
    pub features: BTreeMap<String, bool>,
    pub folder_views: BTreeMap<String, bool>,
    pub show_hidden: bool,
    pub grid: bool,
    pub theme: String,
    pub kde_connect: bool,
    pub smooth_scroll: bool,
    pub icon_zoom: i8,
    pub search_index: bool,
    pub blur_dialogs: bool,
    pub material_expressive: bool,
    pub material_seed: String,
    pub material_caelestia: bool,
    pub rounded_icons: bool,
    pub tabs: Vec<String>,
    pub active_tab: usize,
}

impl Default for Data {
    fn default() -> Self {
        Self {
            folders: BTreeMap::new(),
            folder_sorts: BTreeMap::new(),
            tags: BTreeMap::new(),
            features: BTreeMap::new(),
            folder_views: BTreeMap::new(),
            show_hidden: false,
            grid: false,
            theme: String::new(),
            kde_connect: false,
            smooth_scroll: true,
            icon_zoom: 0,
            search_index: false,
            blur_dialogs: true,
            material_expressive: false,
            material_seed: DEFAULT_MATERIAL_SEED.into(),
            material_caelestia: false,
            rounded_icons: false,
            tabs: Vec::new(),
            active_tab: 0,
        }
    }
}

pub fn data_path() -> PathBuf {
    glib::user_data_dir().join("refiled/state.json")
}

impl Data {
    pub fn load_state() -> io::Result<Self> {
        let legacy = glib::user_data_dir().join("file-canvas/state.json");
        Self::load_with_legacy(&data_path(), &legacy)
    }

    fn load_with_legacy(path: &Path, legacy: &Path) -> io::Result<Self> {
        match fs::File::open(path).or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                fs::File::open(legacy)
            } else {
                Err(error)
            }
        }) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file)).map_err(Into::into),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let bytes = serde_json::to_vec(self)?;
        glib::file_set_contents(path, &bytes).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_independent_folders_and_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.json");
        let legacy = directory.path().join("legacy/state.json");
        let mut data = Data::load_with_legacy(&path, &legacy).unwrap();
        let layout = data.folders.entry("file:///one".into()).or_default();
        layout.open = true;
        layout.zoom_at(Point::new(40.0, 30.0), 1.5);
        layout
            .positions
            .insert("file:///one/file".into(), Point::new(-70.0, 80.0));
        layout.notes.push(Note {
            id: "note-1".into(),
            position: Point::new(24.0, 48.0),
            text: "One line\nAnother line".into(),
        });
        data.folders.entry("file:///two".into()).or_default();
        let folder_sort = crate::files::SortOrder {
            field: crate::files::SortField::Size,
            descending: true,
            folders_first: false,
        };
        data.folder_sorts.insert("file:///one".into(), folder_sort);
        data.grid = true;
        data.kde_connect = true;
        assert!(data.smooth_scroll);
        data.smooth_scroll = false;
        data.icon_zoom = 2;
        assert!(data.blur_dialogs);
        data.blur_dialogs = false;
        assert!(!data.material_expressive);
        assert_eq!(data.material_seed, DEFAULT_MATERIAL_SEED);
        data.material_expressive = true;
        data.material_seed = "#108b6d".into();
        assert!(!data.material_caelestia);
        data.material_caelestia = true;
        assert!(!data.rounded_icons);
        data.rounded_icons = true;
        data.save(&path).unwrap();
        let restored = Data::load_with_legacy(&path, &legacy).unwrap();
        assert!(restored.grid);
        assert!(restored.kde_connect);
        assert!(!restored.smooth_scroll);
        assert_eq!(restored.icon_zoom, 2);
        assert!(!restored.blur_dialogs);
        assert!(restored.material_expressive);
        assert_eq!(restored.material_seed, "#108b6d");
        assert!(restored.material_caelestia);
        assert!(restored.rounded_icons);
        assert_eq!(restored.folder_sorts.get("file:///one"), Some(&folder_sort));
        assert!(!restored.folder_sorts.contains_key("file:///two"));
        assert!(restored.folders["file:///one"].open);
        assert_eq!(restored.folders["file:///one"].zoom, 1.5);
        assert_eq!(
            restored.folders["file:///one"].positions["file:///one/file"],
            Point::new(-70.0, 80.0)
        );
        assert!(!restored.folders["file:///two"].open);
        assert!(restored.folders["file:///two"].notes.is_empty());
        let note = &restored.folders["file:///one"].notes[0];
        assert_eq!(note.id, "note-1");
        assert_eq!(note.position, Point::new(24.0, 48.0));
        assert_eq!(note.text, "One line\nAnother line");
        assert_eq!(
            restored.folders["file:///one"].screen(Point::new(40.0, 30.0)),
            Point::new(40.0, 30.0)
        );
    }

    #[test]
    fn enables_smooth_scroll_for_existing_settings_without_the_option() {
        let data: Data = serde_json::from_str(r#"{"grid":true}"#).unwrap();
        assert!(data.smooth_scroll);
        assert!(data.blur_dialogs);
    }

    #[test]
    fn loads_legacy_state_until_refiled_saves_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("refiled/state.json");
        let legacy = directory.path().join("file-canvas/state.json");
        let original = Data {
            grid: true,
            ..Data::default()
        };
        original.save(&legacy).unwrap();

        let mut data = Data::load_with_legacy(&path, &legacy).unwrap();
        assert!(data.grid);
        data.grid = false;
        data.save(&path).unwrap();
        assert!(!Data::load_with_legacy(&path, &legacy).unwrap().grid);
        assert!(Data::load_with_legacy(&legacy, &path).unwrap().grid);
    }
}
