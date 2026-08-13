use crate::model::{
    clamp_palette_position, filter_actions, toggle_palette_visibility, Action, OperationEvent,
    OperationRequest, PlatformEvent, ScreenPoint, SelectionContext, WorkArea,
};
use crate::operations::validate_repository_name;
use crate::platform::PlatformRuntime;
use eframe::egui;
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError};
use std::thread::JoinHandle;

const WINDOW_SIZE: (i32, i32) = (560, 460);

struct OriginConfirmation {
    origin: String,
    reply: SyncSender<bool>,
}

pub struct AppState {
    runtime: PlatformRuntime,
    operation_tx: Option<Sender<OperationRequest>>,
    operation_rx: Receiver<OperationEvent>,
    worker: Option<JoinHandle<()>>,
    selected: Option<SelectionContext>,
    repo_name: String,
    query: String,
    actions: Vec<Action>,
    selected_action: usize,
    palette_visible: bool,
    create_form_visible: bool,
    about_visible: bool,
    focus_search: bool,
    focused_since_show: bool,
    focus_retry_frames: u8,
    cursor: ScreenPoint,
    work_area: WorkArea,
    status: Option<(String, bool)>,
    confirmation: Option<OriginConfirmation>,
    exiting: bool,
    context_registered: bool,
}

impl AppState {
    pub fn new(
        runtime: PlatformRuntime,
        operation_tx: Sender<OperationRequest>,
        operation_rx: Receiver<OperationEvent>,
        worker: JoinHandle<()>,
    ) -> Self {
        Self {
            runtime,
            operation_tx: Some(operation_tx),
            operation_rx,
            worker: Some(worker),
            selected: None,
            repo_name: String::new(),
            query: String::new(),
            actions: filter_actions(""),
            selected_action: 0,
            palette_visible: false,
            create_form_visible: false,
            about_visible: false,
            focus_search: false,
            focused_since_show: false,
            focus_retry_frames: 0,
            cursor: ScreenPoint { x: 0, y: 0 },
            work_area: WorkArea {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
                dpi_scale: 1.0,
            },
            status: None,
            confirmation: None,
            exiting: false,
            context_registered: false,
        }
    }

    pub fn register_context(&mut self, ctx: &egui::Context) {
        self.runtime.set_context(ctx.clone());
        self.context_registered = true;
    }

    fn open_palette(
        &mut self,
        ctx: &egui::Context,
        cursor: ScreenPoint,
        work_area: WorkArea,
        selection: Option<SelectionContext>,
    ) {
        self.cursor = cursor;
        self.work_area = work_area;
        self.selected = selection;
        self.repo_name = self
            .selected
            .as_ref()
            .map(|item| item.default_repo_name.clone())
            .unwrap_or_default();
        self.query.clear();
        self.actions = filter_actions("");
        self.selected_action = 0;
        self.create_form_visible = false;
        self.about_visible = false;
        if let Some(confirmation) = self.confirmation.take() {
            let _ = confirmation.reply.send(false);
        }
        self.status = None;
        self.palette_visible = true;
        self.focus_search = true;
        self.focused_since_show = false;
        self.focus_retry_frames = 3;
        self.position_and_show(ctx);
    }

    fn position_and_show(&self, ctx: &egui::Context) {
        let target_dpi = self.work_area.dpi_scale.max(0.5);
        let physical_size = (
            (WINDOW_SIZE.0 as f32 * target_dpi).ceil() as i32,
            (WINDOW_SIZE.1 as f32 * target_dpi).ceil() as i32,
        );
        let position = clamp_palette_position(self.cursor, self.work_area, physical_size);
        // OuterPosition is expressed in the root viewport's current logical points. The
        // native window can still be on its old monitor at this instant, so divide by
        // the current viewport scale while clamping against the target monitor's scale.
        let viewport_dpi = ctx.input(|input| input.pixels_per_point).max(0.5);
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
            position.x as f32 / viewport_dpi,
            position.y as f32 / viewport_dpi,
        )));
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_palette(&mut self, ctx: &egui::Context) {
        self.palette_visible = false;
        self.focused_since_show = false;
        self.focus_retry_frames = 0;
        if let Some(confirmation) = self.confirmation.take() {
            let _ = confirmation.reply.send(false);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn set_status(&mut self, message: impl Into<String>, is_error: bool) {
        self.status = Some((message.into(), is_error));
    }

    fn send_request(&mut self, request: OperationRequest) {
        let Some(sender) = self.operation_tx.as_ref() else {
            self.set_status("The operation worker is unavailable.", true);
            return;
        };
        if sender.send(request).is_err() {
            self.set_status("The operation worker stopped unexpectedly.", true);
        }
    }

    fn execute_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::ZipFolder => {
                let Some(selection) = self.selected.clone() else {
                    self.set_status("Select a file or folder in Explorer first.", true);
                    return;
                };
                self.set_status("Starting ZIP operation…", false);
                self.send_request(OperationRequest::ZipFolder { selection });
            }
            Action::CreateRemote => {
                if self.selected.is_none() {
                    self.set_status("Select a file or folder in Explorer first.", true);
                } else {
                    self.create_form_visible = true;
                    self.about_visible = false;
                    self.focus_search = false;
                    self.set_status("Choose a private repository name, then create it.", false);
                }
            }
            Action::About => {
                self.about_visible = true;
                self.create_form_visible = false;
                self.status = None;
            }
            Action::Exit => self.request_exit(ctx),
        }
    }

    fn submit_create_remote(&mut self) {
        let Some(selection) = self.selected.clone() else {
            self.set_status("Select a file or folder in Explorer first.", true);
            return;
        };
        let Ok(repository_name) = validate_repository_name(&self.repo_name) else {
            self.set_status("Enter a valid GitHub repository name.", true);
            return;
        };
        self.create_form_visible = false;
        self.set_status("Starting GitHub operation…", false);
        self.send_request(OperationRequest::CreateRemote {
            selection,
            repository_name,
        });
    }

    fn request_exit(&mut self, ctx: &egui::Context) {
        self.exiting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn drain_platform_events(&mut self, ctx: &egui::Context) {
        loop {
            match self.runtime.events.try_recv() {
                Ok(event) => match event {
                    PlatformEvent::TogglePalette {
                        cursor,
                        work_area,
                        selection,
                    } => {
                        if toggle_palette_visibility(self.palette_visible) {
                            self.open_palette(ctx, cursor, work_area, selection);
                        } else {
                            self.hide_palette(ctx);
                        }
                    }
                    PlatformEvent::ShowPalette {
                        cursor,
                        work_area,
                        selection,
                    } => {
                        self.open_palette(ctx, cursor, work_area, selection);
                    }
                    PlatformEvent::About { cursor, work_area } => {
                        self.open_palette(ctx, cursor, work_area, None);
                        self.about_visible = true;
                    }
                    PlatformEvent::ExitRequested => self.request_exit(ctx),
                    PlatformEvent::TaskbarCreated => {}
                    PlatformEvent::HotkeyUnavailable(message) => {
                        self.set_status(message, true);
                    }
                },
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    fn drain_operation_events(&mut self) {
        loop {
            match self.operation_rx.try_recv() {
                Ok(event) => match event {
                    OperationEvent::Started(message) => self.set_status(message, false),
                    OperationEvent::NeedsOriginConfirmation { origin, reply } => {
                        self.confirmation = Some(OriginConfirmation { origin, reply });
                        self.set_status(
                            "This project already has an origin. Replace it after the push?",
                            false,
                        );
                    }
                    OperationEvent::Succeeded(message) => {
                        self.confirmation = None;
                        self.set_status(message, false);
                    }
                    OperationEvent::Failed(message) => {
                        self.confirmation = None;
                        self.set_status(message, true);
                    }
                },
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let (escape, down, up, enter, focused, unfocused) = ctx.input(|input| {
            let mut focused = false;
            let mut unfocused = false;
            for event in &input.events {
                if let egui::Event::WindowFocused(value) = event {
                    if *value {
                        focused = true;
                    } else {
                        unfocused = true;
                    }
                }
            }
            (
                input.key_pressed(egui::Key::Escape),
                input.key_pressed(egui::Key::ArrowDown),
                input.key_pressed(egui::Key::ArrowUp),
                input.key_pressed(egui::Key::Enter),
                focused,
                unfocused,
            )
        });
        if focused {
            self.focused_since_show = true;
        }
        if unfocused && self.focused_since_show && self.palette_visible {
            self.hide_palette(ctx);
            return;
        }
        if !self.palette_visible {
            return;
        }
        if escape {
            self.hide_palette(ctx);
        } else if down && !self.actions.is_empty() {
            self.selected_action = (self.selected_action + 1) % self.actions.len();
        } else if up && !self.actions.is_empty() {
            self.selected_action = if self.selected_action == 0 {
                self.actions.len() - 1
            } else {
                self.selected_action - 1
            };
        } else if enter && !self.actions.is_empty() && !self.create_form_visible {
            self.execute_action(ctx, self.actions[self.selected_action]);
        }
    }

    fn draw_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.heading("Git Cursor Menu");
            ui.add_space((ui.available_width() - 28.0).max(0.0));
            if ui.small_button("×").clicked() {
                self.hide_palette(ctx);
            }
        });
        ui.add_space(4.0);
    }

    fn draw_confirmation(&mut self, ui: &mut egui::Ui) {
        let Some(confirmation) = self.confirmation.take() else {
            return;
        };
        let origin = confirmation.origin.clone();
        let mut decision = None;
        ui.group(|ui| {
            ui.label(egui::RichText::new("Replace existing origin?").strong());
            ui.label(&origin);
            ui.horizontal(|ui| {
                if ui.button("Yes, replace origin").clicked() {
                    decision = Some(true);
                }
                if ui.button("No").clicked() {
                    decision = Some(false);
                }
            });
        });
        match decision {
            Some(value) => {
                let _ = confirmation.reply.send(value);
                self.set_status(
                    if value {
                        "Continuing GitHub operation…"
                    } else {
                        "Cancelling GitHub operation…"
                    },
                    false,
                );
            }
            None => self.confirmation = Some(confirmation),
        }
        ui.add_space(8.0);
    }

    fn draw_create_form(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.label(egui::RichText::new("Create a private GitHub repository").strong());
            ui.horizontal(|ui| {
                ui.label("Name");
                let response = ui.text_edit_singleline(&mut self.repo_name);
                if self.focus_search {
                    response.request_focus();
                    self.focus_search = false;
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Create and push").clicked() {
                    self.submit_create_remote();
                }
                if ui.button("Cancel").clicked() {
                    self.create_form_visible = false;
                }
            });
        });
        ui.add_space(8.0);
    }

    fn draw_about(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.label(egui::RichText::new("Git Cursor Menu").strong());
            ui.label("Native egui/eframe command palette for Windows Explorer.");
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("Alt+9 opens the Git menu at the cursor.");
            ui.label("Tray actions remain available when the palette is hidden.");
        });
        ui.add_space(8.0);
    }

    fn draw_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut current_group = "";
        for (index, action) in self.actions.clone().into_iter().enumerate() {
            if action.group() != current_group {
                current_group = action.group();
                ui.add_space(4.0);
                ui.label(egui::RichText::new(current_group).small().weak());
            }
            let selected = index == self.selected_action;
            let response = ui.selectable_label(
                selected,
                egui::RichText::new(action.label()).size(16.0),
            );
            ui.label(egui::RichText::new(action.description()).small().weak());
            if response.clicked() {
                self.selected_action = index;
                self.execute_action(ctx, action);
            }
        }
        if self.actions.is_empty() {
            ui.label("No matching actions.");
        }
    }
}

impl eframe::App for AppState {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.palette_visible {
            return;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::default().inner_margin(18.0))
            .show_inside(ui, |ui| {
                let context = ui.ctx().clone();
                self.draw_header(ui, &context);
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Search actions…")
                        .desired_width(f32::INFINITY),
                );
                if self.focus_search {
                    response.request_focus();
                    self.focus_search = false;
                }
                if response.changed() {
                    self.actions = filter_actions(&self.query);
                    self.selected_action = 0;
                }
                ui.add_space(10.0);
                if self.about_visible {
                    self.draw_about(ui);
                }
                if self.create_form_visible {
                    self.draw_create_form(ui);
                }
                self.draw_confirmation(ui);
                if let Some((message, is_error)) = &self.status {
                    let color = if *is_error {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.colored_label(color, message);
                    ui.add_space(8.0);
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.draw_actions(ui, &context));
            });
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.context_registered {
            self.register_context(ctx);
        }
        self.drain_platform_events(ctx);
        self.drain_operation_events();

        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if close_requested && !self.exiting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_palette(ctx);
        }
        self.handle_input(ctx);
        if self.palette_visible && self.focus_retry_frames > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus_retry_frames -= 1;
        }
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        if let Some(confirmation) = self.confirmation.take() {
            let _ = confirmation.reply.send(false);
        }
        drop(self.operation_tx.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
