use std::fs;
use std::path::{Path, PathBuf};

use git_cursor_menu_egui::model::{
    clamp_palette_position, default_repository_name, filter_actions, toggle_palette_visibility,
    Action, ScreenPoint, WorkArea,
};
use git_cursor_menu_egui::operations::{archive_candidate, validate_repository_name};

#[test]
fn search_filters_actions_case_insensitively_and_keeps_order() {
    let actions = filter_actions("REMOTE");
    assert_eq!(actions, vec![Action::CreateRemote]);
}

#[test]
fn repeated_hotkey_toggles_the_palette_closed() {
    assert!(toggle_palette_visibility(false));
    assert!(!toggle_palette_visibility(true));
}

#[test]
fn repository_name_validation_rejects_shell_control_input() {
    assert!(validate_repository_name("my-repo").is_ok());
    assert!(validate_repository_name("").is_err());
    assert!(validate_repository_name("bad\nname").is_err());
    assert!(validate_repository_name("-bad").is_err());
}

#[test]
fn default_repository_name_matches_file_and_folder_behavior() {
    let root = std::env::temp_dir().join(format!("git-cursor-menu-test-{}", std::process::id()));
    let project = root.join("project");
    fs::create_dir_all(&project).expect("create test project");
    let file = project.join("README.md");
    fs::write(&file, b"test").expect("create test file");
    assert_eq!(default_repository_name(&project), "project");
    assert_eq!(default_repository_name(&file), "project");
    fs::remove_dir_all(root).expect("remove test project");
}

#[test]
fn archive_candidate_adds_numbered_suffixes() {
    let candidate = archive_candidate(Path::new(r"C:\src\project"), |path| {
        path == Path::new(r"C:\src\project.zip")
            || path == Path::new(r"C:\src\project (1).zip")
    });
    assert_eq!(candidate, PathBuf::from(r"C:\src\project (2).zip"));
}

#[test]
fn palette_position_is_clamped_to_work_area() {
    let area = WorkArea {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
        dpi_scale: 1.0,
    };
    let clamped = clamp_palette_position(ScreenPoint { x: 1900, y: 1070 }, area, (520, 420));
    assert_eq!(clamped, ScreenPoint { x: 1400, y: 660 });
}
