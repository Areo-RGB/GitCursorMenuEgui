use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub dpi_scale: f32,
}

impl WorkArea {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(1)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(1)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionContext {
    pub path: PathBuf,
    pub display_name: String,
    pub default_repo_name: String,
}

impl SelectionContext {
    pub fn from_path(path: PathBuf) -> Self {
        let display_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let default_repo_name = default_repository_name(&path);
        Self {
            path,
            display_name,
            default_repo_name,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    ZipFolder,
    CreateRemote,
    About,
    Exit,
}

impl Action {
    pub const ALL: [Action; 4] = [
        Action::CreateRemote,
        Action::ZipFolder,
        Action::About,
        Action::Exit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::ZipFolder => "Zip Folder",
            Action::CreateRemote => "Create Remote",
            Action::About => "About Git Cursor Menu",
            Action::Exit => "Exit",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Action::ZipFolder => "Create a Git-aware ZIP beside the selected item",
            Action::CreateRemote => "Create a private GitHub repository and push the project",
            Action::About => "Version and runtime information",
            Action::Exit => "Stop the tray helper",
        }
    }

    pub fn group(self) -> &'static str {
        match self {
            Action::ZipFolder | Action::CreateRemote => "Git actions",
            Action::About | Action::Exit => "Application",
        }
    }

    fn matches(self, query: &str) -> bool {
        let query = query.trim().to_ascii_lowercase();
        query.is_empty()
            || self.label().to_ascii_lowercase().contains(&query)
            || self.description().to_ascii_lowercase().contains(&query)
    }
}

pub fn filter_actions(query: &str) -> Vec<Action> {
    Action::ALL
        .into_iter()
        .filter(|action| action.matches(query))
        .collect()
}

pub fn toggle_palette_visibility(currently_visible: bool) -> bool {
    !currently_visible
}

pub fn default_repository_name(path: &Path) -> String {
    let candidate = if path.is_file() {
        path.parent().and_then(Path::file_name)
    } else {
        path.file_name()
    };
    candidate
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("repository")
        .to_string()
}

pub fn clamp_palette_position(
    cursor: ScreenPoint,
    area: WorkArea,
    window_size: (i32, i32),
) -> ScreenPoint {
    let (width, height) = window_size;
    let max_x = (area.right - width).max(area.left);
    let max_y = (area.bottom - height).max(area.top);
    ScreenPoint {
        x: cursor.x.clamp(area.left, max_x),
        y: cursor.y.clamp(area.top, max_y),
    }
}

#[derive(Debug)]
pub enum PlatformEvent {
    TogglePalette {
        cursor: ScreenPoint,
        work_area: WorkArea,
        selection: Option<SelectionContext>,
    },
    ShowPalette {
        cursor: ScreenPoint,
        work_area: WorkArea,
        selection: Option<SelectionContext>,
    },
    About {
        cursor: ScreenPoint,
        work_area: WorkArea,
    },
    ExitRequested,
    TaskbarCreated,
    HotkeyUnavailable(String),
}

#[derive(Debug)]
pub enum OperationRequest {
    ZipFolder {
        selection: SelectionContext,
    },
    CreateRemote {
        selection: SelectionContext,
        repository_name: String,
    },
}

#[derive(Debug)]
pub enum OperationEvent {
    Started(String),
    NeedsOriginConfirmation {
        origin: String,
        reply: SyncSender<bool>,
    },
    Succeeded(String),
    Failed(String),
}
