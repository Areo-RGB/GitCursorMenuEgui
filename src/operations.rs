use crate::model::{OperationEvent, OperationRequest, SelectionContext};
use crate::platform::RepaintHandle;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub fn spawn_worker(
    requests: Receiver<OperationRequest>,
    events: Sender<OperationEvent>,
    repaint: RepaintHandle,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("git-cursor-menu-operations".into())
        .spawn(move || {
            while let Ok(request) = requests.recv() {
                match request {
                    OperationRequest::ZipFolder { selection } => {
                        send_event(
                            &events,
                            &repaint,
                            OperationEvent::Started(format!(
                                "Creating a ZIP for {}…",
                                selection.display_name
                            )),
                        );
                        let result = zip_folder(&selection)
                            .map(|path| format!("Created archive:\n{}", path.to_string_lossy()));
                        finish_operation(result, &events, &repaint);
                    }
                    OperationRequest::CreateRemote {
                        selection,
                        repository_name,
                    } => {
                        send_event(
                            &events,
                            &repaint,
                            OperationEvent::Started(format!(
                                "Creating GitHub repository {repository_name}…"
                            )),
                        );
                        let events_for_confirmation = events.clone();
                        let repaint_for_confirmation = repaint.clone();
                        let result = create_remote(&selection, &repository_name, move |origin| {
                            let (reply_tx, reply_rx) = mpsc::sync_channel(1);
                            send_event(
                                &events_for_confirmation,
                                &repaint_for_confirmation,
                                OperationEvent::NeedsOriginConfirmation {
                                    origin: origin.to_string(),
                                    reply: reply_tx,
                                },
                            );
                            reply_rx.recv_timeout(COMMAND_TIMEOUT).unwrap_or(false)
                        });
                        finish_operation(result, &events, &repaint);
                    }
                }
            }
        })
        .expect("operation worker thread should start")
}

fn send_event(events: &Sender<OperationEvent>, repaint: &RepaintHandle, event: OperationEvent) {
    if events.send(event).is_ok() {
        repaint.request();
    }
}

fn finish_operation(
    result: Result<String, OperationError>,
    events: &Sender<OperationEvent>,
    repaint: &RepaintHandle,
) {
    let event = match result {
        Ok(message) => OperationEvent::Succeeded(message),
        Err(error) => OperationEvent::Failed(error.to_string()),
    };
    send_event(events, repaint, event);
}

#[derive(Debug, Error)]
pub enum OperationError {
    #[error("The selected path no longer exists:\n{0}")]
    MissingSelection(PathBuf),
    #[error("Enter a valid GitHub repository name.")]
    InvalidRepositoryName,
    #[error("No Git repository was found for:\n{0}")]
    NotARepository(PathBuf),
    #[error("The selected path is outside its Git repository:\n{0}")]
    OutsideRepository(PathBuf),
    #[error("The operation was cancelled.")]
    Cancelled,
    #[error("{0}")]
    Process(String),
    #[error("{0}")]
    Filesystem(String),
}

pub fn validate_repository_name(name: &str) -> Result<String, OperationError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|character| character == '\r' || character == '\n')
    {
        return Err(OperationError::InvalidRepositoryName);
    }
    Ok(trimmed.to_string())
}

pub fn archive_candidate<F>(selected: &Path, exists: F) -> PathBuf
where
    F: Fn(&Path) -> bool,
{
    let name = selected
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let fallback_value = selected.to_string_lossy();
            let fallback = fallback_value.trim_end_matches(&['\\', '/'][..]);
            let component = fallback
                .rsplit(&['\\', '/'][..])
                .next()
                .unwrap_or("")
                .trim_end_matches(':');
            if !component.is_empty() {
                component.to_string()
            } else {
                fallback
                    .strip_suffix(':')
                    .and_then(|drive| drive.rsplit(&['\\', '/'][..]).next())
                    .filter(|drive| !drive.is_empty())
                    .unwrap_or("archive")
                    .to_string()
            }
        });
    let output_dir = selected
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| {
            if selected.is_absolute() {
                selected
            } else {
                Path::new(".")
            }
        });
    let mut candidate = output_dir.join(format!("{name}.zip"));
    let mut suffix = 1;
    while exists(&candidate) {
        candidate = output_dir.join(format!("{name} ({suffix}).zip"));
        suffix += 1;
    }
    candidate
}

pub fn zip_folder(selection: &SelectionContext) -> Result<PathBuf, OperationError> {
    let selected = selection.path.as_path();
    if !selected.exists() {
        return Err(OperationError::MissingSelection(selected.to_path_buf()));
    }

    let working_directory = if selected.is_dir() {
        selected
    } else {
        selected.parent().unwrap_or(Path::new("."))
    };
    let environment = command_environment();
    let repository_root = git_root(working_directory, &environment)?;
    let selected_resolved = selected
        .canonicalize()
        .map_err(|error| OperationError::Filesystem(error.to_string()))?;
    let relative_path = selected_resolved
        .strip_prefix(&repository_root)
        .map_err(|_| OperationError::OutsideRepository(selected.to_path_buf()))?;
    let pathspec = if relative_path.as_os_str().is_empty() {
        ".".to_string()
    } else {
        path_to_git_string(relative_path)
    };
    let output_path = archive_candidate(selected, Path::exists);
    let temporary_directory = TemporaryDirectory::new("git-cursor-index")?;
    let index_path = temporary_directory.path().join("index");
    let mut temporary_environment = environment.clone();
    temporary_environment.insert(
        "GIT_INDEX_FILE".to_string(),
        index_path.to_string_lossy().into_owned(),
    );

    for args in [
        vec![
            "-C".to_string(),
            repository_root.to_string_lossy().into_owned(),
            "read-tree".to_string(),
            "--empty".to_string(),
        ],
        vec![
            "-C".to_string(),
            repository_root.to_string_lossy().into_owned(),
            "add".to_string(),
            "-A".to_string(),
            "--".to_string(),
            pathspec.clone(),
        ],
    ] {
        let output = run_command("git", &args, &repository_root, &temporary_environment)?;
        ensure_success("Git could not apply the repository ignore rules.", output)?;
    }

    let tree_output = run_command(
        "git",
        &[
            "-C".to_string(),
            repository_root.to_string_lossy().into_owned(),
            "write-tree".to_string(),
        ],
        &repository_root,
        &temporary_environment,
    )?;
    ensure_success(
        "Git could not create the temporary archive tree.",
        tree_output.clone(),
    )?;
    let tree_id = first_line(&tree_output.stdout).ok_or_else(|| {
        OperationError::Process("Git did not return a temporary archive tree.".into())
    })?;

    let archive_args = archive_command(
        &repository_root,
        &output_path,
        tree_id,
        &pathspec,
        relative_path,
    );
    let archive_output = run_command(
        "git",
        &archive_args,
        &repository_root,
        &temporary_environment,
    )?;
    ensure_success("Git archive failed.", archive_output)?;
    Ok(output_path)
}

pub fn archive_command(
    repository_root: &Path,
    output_path: &Path,
    tree_id: &str,
    pathspec: &str,
    relative_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-C".to_string(),
        repository_root.to_string_lossy().into_owned(),
        "archive".to_string(),
        "--format=zip".to_string(),
        "--output".to_string(),
        output_path.to_string_lossy().into_owned(),
        tree_id.to_string(),
    ];
    if !relative_path.as_os_str().is_empty() {
        args.push("--".to_string());
        args.push(pathspec.to_string());
    }
    args
}

pub fn create_remote<F>(
    selection: &SelectionContext,
    repository_name: &str,
    confirm_overwrite: F,
) -> Result<String, OperationError>
where
    F: FnOnce(&str) -> bool,
{
    let name = validate_repository_name(repository_name)?;
    let selected = selection.path.as_path();
    if !selected.exists() {
        return Err(OperationError::MissingSelection(selected.to_path_buf()));
    }
    let working_directory = if selected.is_dir() {
        selected
    } else {
        selected.parent().unwrap_or(Path::new("."))
    };
    let environment = command_environment();
    let repository_root = git_root(working_directory, &environment)?;
    let existing_origin = remote_url(&repository_root, "origin", &environment)?;
    if let Some(origin) = existing_origin.as_deref() {
        if !confirm_overwrite(origin) {
            return Err(OperationError::Cancelled);
        }
    }

    let temporary_remote = existing_origin
        .as_ref()
        .map(|_| unique_remote_name(&repository_root, &environment));
    let remote_name = temporary_remote.as_deref().unwrap_or("origin");

    // Install the rollback guard before invoking `gh`: a timeout or partial
    // GitHub CLI failure can still leave its temporary remote behind.
    let mut rollback = match (existing_origin.clone(), temporary_remote.clone()) {
        (Some(origin), Some(temp_remote)) => Some(OriginRollback::new(
            repository_root.clone(),
            origin,
            temp_remote,
            environment.clone(),
        )),
        _ => None,
    };
    let gh_args = create_remote_command(&name, &repository_root, remote_name);
    let gh_output = run_command("gh", &gh_args, &repository_root, &environment)?;
    ensure_success(
        "GitHub CLI could not create the repository.",
        gh_output.clone(),
    )?;

    let new_remote_url = extract_remote_url(&gh_output.stdout).or_else(|| {
        temporary_remote
            .as_deref()
            .or(Some("origin"))
            .and_then(|remote| {
                remote_url(&repository_root, remote, &environment)
                    .ok()
                    .flatten()
            })
    });
    let new_remote_url = new_remote_url.ok_or_else(|| {
        OperationError::Process("GitHub CLI did not return the new repository URL.".into())
    })?;

    if let (Some(temp_remote), Some(rollback_guard)) = (temporary_remote, rollback.as_mut()) {
        let set_origin = run_git(
            &repository_root,
            &["remote", "set-url", "origin", &new_remote_url],
            &environment,
        )?;
        ensure_success(
            "The new remote was created, but origin was not replaced.",
            set_origin,
        )?;
        let cleanup = run_git(
            &repository_root,
            &["remote", "remove", &temp_remote],
            &environment,
        )?;
        ensure_success("The temporary remote could not be removed.", cleanup)?;
        rollback_guard.commit();
        Ok(format!(
            "Created {new_remote_url}\nLocal origin replaced; the previous remote was not deleted."
        ))
    } else {
        Ok(format!("Created {new_remote_url}"))
    }
}

fn create_remote_command(
    repository_name: &str,
    repository_root: &Path,
    remote_name: &str,
) -> Vec<String> {
    vec![
        "repo".to_string(),
        "create".to_string(),
        repository_name.to_string(),
        "--private".to_string(),
        "--source".to_string(),
        repository_root.to_string_lossy().into_owned(),
        "--remote".to_string(),
        remote_name.to_string(),
        "--push".to_string(),
    ]
}

fn command_environment() -> HashMap<String, String> {
    let mut environment: HashMap<String, String> = std::env::vars().collect();
    environment.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    environment.insert("GCM_INTERACTIVE".into(), "never".into());
    environment.insert("GH_PROMPT_DISABLED".into(), "1".into());
    environment
}

fn git_root(
    working_directory: &Path,
    environment: &HashMap<String, String>,
) -> Result<PathBuf, OperationError> {
    let output = run_command(
        "git",
        &[
            "-C".to_string(),
            working_directory.to_string_lossy().into_owned(),
            "rev-parse".to_string(),
            "--show-toplevel".to_string(),
        ],
        working_directory,
        environment,
    )?;
    if !output.status.success() {
        return Err(OperationError::NotARepository(
            working_directory.to_path_buf(),
        ));
    }
    let root = first_line(&output.stdout)
        .ok_or_else(|| OperationError::Process("Git did not report a repository root.".into()))?;
    PathBuf::from(root)
        .canonicalize()
        .map_err(|error| OperationError::Filesystem(error.to_string()))
}

fn remote_url(
    repository_root: &Path,
    remote: &str,
    environment: &HashMap<String, String>,
) -> Result<Option<String>, OperationError> {
    let output = run_git(repository_root, &["remote", "get-url", remote], environment)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(first_line(&output.stdout))
}

fn unique_remote_name(repository_root: &Path, environment: &HashMap<String, String>) -> String {
    let output = run_git(repository_root, &["remote"], environment).ok();
    let existing: Vec<String> = output
        .as_ref()
        .filter(|result| result.status.success())
        .map(|result| {
            String::from_utf8_lossy(&result.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let base = format!("codex-create-{}", std::process::id());
    if !existing.iter().any(|value| value == &base) {
        return base;
    }
    (1..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|candidate| !existing.iter().any(|value| value == candidate))
        .unwrap_or_else(|| format!("{base}-fallback"))
}

fn run_git(
    repository_root: &Path,
    args: &[&str],
    environment: &HashMap<String, String>,
) -> Result<Output, OperationError> {
    let args = args
        .iter()
        .map(|value| (*value).to_string())
        .collect::<Vec<_>>();
    run_command("git", &args, repository_root, environment)
}

fn run_command(
    program: &str,
    args: &[String],
    current_dir: &Path,
    environment: &HashMap<String, String>,
) -> Result<Output, OperationError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(current_dir)
        .envs(environment)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .spawn()
        .map_err(|error| OperationError::Process(format!("Could not start {program}: {error}")))?;
    wait_for_child(&mut child, program)
}

fn wait_for_child(child: &mut Child, program: &str) -> Result<Output, OperationError> {
    wait_for_child_with_timeout(child, program, COMMAND_TIMEOUT)
}

fn wait_for_child_with_timeout(
    child: &mut Child,
    program: &str,
    timeout: Duration,
) -> Result<Output, OperationError> {
    let started = Instant::now();
    loop {
        if child
            .try_wait()
            .map_err(|error| {
                OperationError::Process(format!("Could not wait for {program}: {error}"))
            })?
            .is_some()
        {
            return child.wait_with_output().map_err(|error| {
                OperationError::Process(format!("Could not read {program}: {error}"))
            });
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(OperationError::Process(format!(
                "{program} timed out after {} seconds.",
                timeout.as_secs()
            )));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn ensure_success(message: &str, output: Output) -> Result<(), OperationError> {
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(if output.stderr.is_empty() {
        &output.stdout
    } else {
        &output.stderr
    })
    .trim()
    .to_string();
    Err(OperationError::Process(if detail.is_empty() {
        message.to_string()
    } else {
        format!("{message}\n{detail}")
    }))
}

fn first_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

fn extract_remote_url(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| {
            line.starts_with("https://") || line.starts_with("http://") || line.starts_with("git@")
        })
        .map(str::to_string)
}

fn path_to_git_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    fn new(prefix: &str) -> Result<Self, OperationError> {
        let base = std::env::temp_dir();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for attempt in 0..100_u32 {
            let path = base.join(format!("{prefix}-{}-{stamp}-{attempt}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(OperationError::Filesystem(error.to_string())),
            }
        }
        Err(OperationError::Filesystem(
            "Could not create a temporary Git index directory.".into(),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct OriginRollback {
    repository_root: PathBuf,
    original_origin: String,
    temporary_remote: String,
    environment: HashMap<String, String>,
    committed: bool,
}

impl OriginRollback {
    fn new(
        repository_root: PathBuf,
        original_origin: String,
        temporary_remote: String,
        environment: HashMap<String, String>,
    ) -> Self {
        Self {
            repository_root,
            original_origin,
            temporary_remote,
            environment,
            committed: false,
        }
    }

    fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for OriginRollback {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let _ = run_git(
            &self.repository_root,
            &["remote", "set-url", "origin", &self.original_origin],
            &self.environment,
        );
        let _ = run_git(
            &self.repository_root,
            &["remote", "remove", &self.temporary_remote],
            &self.environment,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_command_preserves_subfolder_layout() {
        let args = archive_command(
            Path::new(r"C:\repo"),
            Path::new(r"C:\repo.zip"),
            "deadbeef",
            "src/tools",
            Path::new("src/tools"),
        );
        assert_eq!(
            args,
            vec![
                "-C",
                r"C:\repo",
                "archive",
                "--format=zip",
                "--output",
                r"C:\repo.zip",
                "deadbeef",
                "--",
                "src/tools",
            ]
        );
    }

    #[test]
    fn archive_command_uses_tree_root_for_repository_selection() {
        let args = archive_command(
            Path::new(r"C:\repo"),
            Path::new(r"C:\repo.zip"),
            "deadbeef",
            ".",
            Path::new(""),
        );
        assert_eq!(
            args,
            vec![
                "-C",
                r"C:\repo",
                "archive",
                "--format=zip",
                "--output",
                r"C:\repo.zip",
                "deadbeef",
            ]
        );
    }

    #[test]
    fn create_remote_command_keeps_each_argument_separate() {
        let args = create_remote_command(
            "my project",
            Path::new(r"C:\work\my project"),
            "codex-create-42",
        );
        assert_eq!(
            args,
            vec![
                "repo",
                "create",
                "my project",
                "--private",
                "--source",
                r"C:\work\my project",
                "--remote",
                "codex-create-42",
                "--push",
            ]
        );
    }

    #[test]
    fn command_environment_disables_interactive_prompts() {
        let environment = command_environment();
        assert_eq!(
            environment.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(
            environment.get("GCM_INTERACTIVE").map(String::as_str),
            Some("never")
        );
        assert_eq!(
            environment.get("GH_PROMPT_DISABLED").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn confirmation_reply_channel_round_trips() {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .send(true)
            .expect("confirmation response should send");
        assert!(receiver
            .recv_timeout(Duration::from_millis(50))
            .expect("confirmation response should arrive"));
    }

    #[cfg(windows)]
    #[test]
    fn timeout_kills_a_blocked_child() {
        let mut child = Command::new("cmd")
            .args(["/C", "ping 127.0.0.1 -n 5 >NUL"])
            .spawn()
            .expect("Windows command processor should be available");
        let result =
            wait_for_child_with_timeout(&mut child, "test-child", Duration::from_millis(20));
        let error = result
            .expect_err("blocked child should time out")
            .to_string();
        assert!(error.contains("timed out"));
    }

    #[test]
    fn origin_rollback_restores_origin_and_removes_temporary_remote() {
        let temporary = TemporaryDirectory::new("git-cursor-rollback-test").expect("temp dir");
        let environment = command_environment();
        let root = temporary.path();
        let output = run_command("git", &["init".into()], root, &environment)
            .expect("git init should start");
        ensure_success("git init failed", output).expect("git init should succeed");
        let output = run_git(
            root,
            &["remote", "add", "origin", "https://old.example/repo.git"],
            &environment,
        )
        .expect("origin should be added");
        ensure_success("adding origin failed", output).expect("origin should be added");
        let output = run_git(
            root,
            &[
                "remote",
                "add",
                "codex-test",
                "https://new.example/repo.git",
            ],
            &environment,
        )
        .expect("temporary remote should be added");
        ensure_success("adding temporary remote failed", output)
            .expect("temporary remote should be added");
        let output = run_git(
            root,
            &[
                "remote",
                "set-url",
                "origin",
                "https://new.example/repo.git",
            ],
            &environment,
        )
        .expect("origin should be changed for the simulated operation");
        ensure_success("changing origin failed", output).expect("origin should be changed");
        {
            let _guard = OriginRollback::new(
                root.to_path_buf(),
                "https://old.example/repo.git".into(),
                "codex-test".into(),
                environment.clone(),
            );
        }
        assert_eq!(
            remote_url(root, "origin", &environment).expect("origin should be readable"),
            Some("https://old.example/repo.git".into())
        );
        assert_eq!(
            remote_url(root, "codex-test", &environment).expect("temporary remote query"),
            None
        );
    }
}
