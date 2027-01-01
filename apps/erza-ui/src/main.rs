use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Label, Layout, Margin,
    Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use serde::{Deserialize, Serialize};

const DEFAULT_DAEMON_URL: &str = "http://127.0.0.1:4319";

// "Aurora" palette: near-black charcoal, graphite surfaces, and a violet -> pink
// accent borrowed from the Lumen ambient-aurora chat theme, tuned for Erza.
const BG: Color32 = Color32::from_rgb(10, 11, 16);
const PANEL: Color32 = Color32::from_rgb(14, 16, 23);
const SIDEBAR: Color32 = Color32::from_rgb(12, 14, 20);
const SURFACE: Color32 = Color32::from_rgb(21, 24, 34);
const SURFACE_2: Color32 = Color32::from_rgb(28, 32, 46);
const SURFACE_HOVER: Color32 = Color32::from_rgb(27, 31, 45);
const INPUT_BG: Color32 = Color32::from_rgb(16, 19, 28);
const BORDER: Color32 = Color32::from_rgb(40, 45, 63);
const BORDER_SOFT: Color32 = Color32::from_rgb(29, 33, 47);
const TEXT: Color32 = Color32::from_rgb(243, 241, 250);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(198, 194, 214);
const TEXT_MUTED: Color32 = Color32::from_rgb(143, 138, 166);
const TEXT_FAINT: Color32 = Color32::from_rgb(112, 108, 133);
const ACCENT: Color32 = Color32::from_rgb(139, 108, 255);
const ACCENT_HOVER: Color32 = Color32::from_rgb(160, 133, 255);
const ACCENT_BRIGHT: Color32 = Color32::from_rgb(190, 168, 255);
const ACCENT_TEAL: Color32 = Color32::from_rgb(95, 227, 209);
const ON_ACCENT: Color32 = Color32::from_rgb(15, 12, 30);
const SUCCESS: Color32 = Color32::from_rgb(91, 224, 164);
const WARNING: Color32 = Color32::from_rgb(255, 184, 108);
const DANGER: Color32 = Color32::from_rgb(255, 107, 138);
const USER_BUBBLE: Color32 = Color32::from_rgb(43, 33, 73);
const USER_BORDER: Color32 = Color32::from_rgb(71, 56, 119);
const SELECTED_BG: Color32 = Color32::from_rgb(32, 28, 55);
const SELECTED_BORDER: Color32 = Color32::from_rgb(101, 79, 180);
const ASSISTANT_BG: Color32 = Color32::from_rgb(17, 20, 29);

const WELCOME_PROMPTS: [&str; 4] = [
    "Summarize this week",
    "Plan a feature",
    "Explain this codebase",
    "Write a test",
];

#[derive(Clone, Debug, Deserialize)]
struct Session {
    id: String,
    title: String,
    message_count: i64,
    updated_at: i64,
}

#[derive(Debug, Deserialize)]
struct SessionsResponse {
    sessions: Vec<Session>,
}

#[derive(Serialize)]
struct RunRequest<'a> {
    session_id: Option<&'a str>,
    prompt: &'a str,
}

#[derive(Debug, Deserialize)]
struct RunResponse {
    session_id: String,
}

#[derive(Clone, Debug, Deserialize)]
struct MessageItem {
    role: String,
    content: Option<String>,
    name: Option<String>,
    #[serde(default)]
    tool_calls: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MessagesResponse {
    messages: Vec<MessageItem>,
}

enum Command {
    Refresh,
    LoadMessages {
        session_id: String,
    },
    Run {
        session_id: Option<String>,
        prompt: String,
    },
}

enum Event {
    Sessions(Result<Vec<Session>, String>),
    Messages {
        session_id: String,
        result: Result<Vec<MessageItem>, String>,
    },
    Run(Result<RunResponse, String>),
}

struct ErzaUi {
    commands: Sender<Command>,
    events: Receiver<Event>,
    sessions: Vec<Session>,
    selected_session: Option<String>,
    search: String,
    prompt: String,
    transcript: Vec<MessageItem>,
    transcript_session: Option<String>,
    transcript_loading: bool,
    transcript_error: Option<String>,
    status: String,
    busy: bool,
    next_refresh: Instant,
    style_ready: bool,
}

impl ErzaUi {
    fn new(daemon_url: String, token: Option<String>) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        spawn_daemon_worker(daemon_url, token, command_rx, event_tx);

        let _ = command_tx.send(Command::Refresh);
        Self {
            commands: command_tx,
            events: event_rx,
            sessions: Vec::new(),
            selected_session: None,
            search: String::new(),
            prompt: String::new(),
            transcript: Vec::new(),
            transcript_session: None,
            transcript_loading: false,
            transcript_error: None,
            status: "Connecting to Erza daemon.".into(),
            busy: false,
            next_refresh: Instant::now() + Duration::from_secs(10),
            style_ready: false,
        }
    }

    fn submit(&mut self) {
        let prompt = self.prompt.trim().to_owned();
        if prompt.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.status = "Running prompt.".into();
        let command = Command::Run {
            session_id: self.selected_session.clone(),
            prompt,
        };
        if self.commands.send(command).is_err() {
            self.busy = false;
            self.status = "Daemon worker stopped".into();
        }
    }

    fn start_new_session(&mut self) {
        self.selected_session = None;
        self.transcript.clear();
        self.transcript_session = None;
        self.transcript_loading = false;
        self.transcript_error = None;
    }

    fn select_session(&mut self, session_id: String) {
        self.selected_session = Some(session_id.clone());
        self.transcript.clear();
        self.transcript_session = Some(session_id.clone());
        self.transcript_loading = true;
        self.transcript_error = None;
        let _ = self.commands.send(Command::LoadMessages { session_id });
    }

    fn reload_transcript(&mut self) {
        if let Some(session_id) = self.selected_session.clone() {
            self.transcript.clear();
            self.transcript_session = Some(session_id.clone());
            self.transcript_loading = true;
            self.transcript_error = None;
            let _ = self.commands.send(Command::LoadMessages { session_id });
        }
    }

    fn receive_events(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(Event::Sessions(Ok(sessions))) => {
                    self.sessions = sessions;
                    if self
                        .selected_session
                        .as_ref()
                        .is_some_and(|selected| !self.sessions.iter().any(|s| &s.id == selected))
                    {
                        self.selected_session = None;
                        self.transcript = Vec::new();
                        self.transcript_session = None;
                        self.transcript_loading = false;
                        self.transcript_error = None;
                    }
                    if !self.busy {
                        self.status = format!("{} session(s)", self.sessions.len());
                    }
                }
                Ok(Event::Sessions(Err(error))) => {
                    if !self.busy {
                        self.status = error;
                    }
                }
                Ok(Event::Run(Ok(result))) => {
                    self.selected_session = Some(result.session_id.clone());
                    self.prompt.clear();
                    self.busy = false;
                    self.transcript_session = Some(result.session_id.clone());
                    self.transcript = Vec::new();
                    self.transcript_loading = true;
                    self.transcript_error = None;
                    let _ = self.commands.send(Command::LoadMessages {
                        session_id: result.session_id.clone(),
                    });
                    let _ = self.commands.send(Command::Refresh);
                }
                Ok(Event::Run(Err(error))) => {
                    self.busy = false;
                    self.status = error;
                    self.transcript_session = None;
                    self.transcript = Vec::new();
                }
                Ok(Event::Messages { session_id, result }) => {
                    if Some(session_id.as_str()) == self.transcript_session.as_deref() {
                        match result {
                            Ok(msgs) => {
                                self.transcript = msgs;
                                self.transcript_loading = false;
                                self.transcript_error = None;
                            }
                            Err(e) => {
                                self.transcript_error = Some(e);
                                self.transcript_loading = false;
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
    }

    fn selected_title(&self) -> Option<&str> {
        let selected = self.selected_session.as_deref()?;
        self.sessions
            .iter()
            .find(|session| session.id == selected)
            .map(|session| session.title.as_str())
    }

    fn selected_message_count(&self) -> i64 {
        let Some(selected) = self.selected_session.as_deref() else {
            return 0;
        };
        self.sessions
            .iter()
            .find(|session| session.id == selected)
            .map(|session| session.message_count)
            .unwrap_or(0)
    }

    fn render_top_bar(&mut self, ui: &mut Ui) {
        let bar_rect = ui.max_rect();
        let drag_right = (bar_rect.right() - 320.0).max(bar_rect.left());
        let drag_rect = Rect::from_min_max(bar_rect.min, egui::pos2(drag_right, bar_rect.bottom()));

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            paint_brand_mark(ui, 36.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("Erza").size(18.0).color(TEXT).strong());
                ui.label(RichText::new("Local console").size(11.0).color(TEXT_MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if window_control(ui, WindowControl::Close).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let maximized = ui
                    .ctx()
                    .input(|input| input.viewport().maximized.unwrap_or(false));
                if window_control(ui, WindowControl::Maximize(maximized)).clicked() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                if window_control(ui, WindowControl::Minimize).clicked() {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ui.add_space(8.0);
                let (dot, status) = status_style(&self.status, self.busy);
                status_pill(ui, dot, &status);
            });
        });

        let drag_response = ui.interact(
            drag_rect,
            ui.id().with("title_bar_drag"),
            Sense::click_and_drag(),
        );
        if drag_response.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag_response.double_clicked() {
            let maximized = ui
                .ctx()
                .input(|input| input.viewport().maximized.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if drag_response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }

    fn render_sidebar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SESSIONS")
                    .size(10.5)
                    .color(TEXT_MUTED)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}", self.sessions.len()))
                        .size(11.0)
                        .color(TEXT_SECONDARY),
                );
            });
        });
        ui.add_space(8.0);

        let width = ui.available_width();
        if primary_button(ui, "New session", width, 36.0, true).clicked() {
            self.start_new_session();
        }
        ui.add_space(10.0);

        ui.add(
            TextEdit::singleline(&mut self.search)
                .hint_text("Search sessions")
                .font(FontId::new(12.5, FontFamily::Proportional))
                .desired_width(f32::INFINITY)
                .frame(
                    Frame::new()
                        .fill(INPUT_BG)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(10, 8)),
                ),
        );
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let count = self.sessions.len();
            let label = if count == 1 {
                "1 conversation".to_owned()
            } else {
                format!("{count} conversations")
            };
            ui.label(RichText::new(label).size(11.0).color(TEXT_MUTED));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if secondary_button(ui, "Refresh", 64.0, 26.0).clicked() {
                    let _ = self.commands.send(Command::Refresh);
                }
            });
        });
        ui.add_space(6.0);

        let list_height = ui.available_height().max(120.0);
        let sessions = self.sessions.clone();
        let selected = self.selected_session.clone();
        let query = self.search.trim().to_lowercase();
        let mut clicked: Option<String> = None;

        ScrollArea::vertical()
            .id_salt("session_list")
            .auto_shrink([false, false])
            .max_height(list_height)
            .show(ui, |ui| {
                let filtered: Vec<&Session> = sessions
                    .iter()
                    .filter(|session| {
                        query.is_empty() || session.title.to_lowercase().contains(&query)
                    })
                    .collect();

                if filtered.is_empty() {
                    if sessions.is_empty() {
                        sidebar_empty_state(
                            ui,
                            "No conversations yet",
                            "Send a prompt to create one.",
                        );
                    } else {
                        sidebar_empty_state(ui, "No matches", "Try a different search.");
                    }
                } else {
                    for session in filtered {
                        let is_selected = selected.as_deref() == Some(session.id.as_str());
                        if session_card(ui, session, is_selected).clicked() {
                            clicked = Some(session.id.clone());
                        }
                    }
                }
            });

        if let Some(session_id) = clicked {
            self.select_session(session_id);
        }
    }

    fn render_conversation(&mut self, ui: &mut Ui) {
        paint_aurora(ui, ui.max_rect());
        let has_selection = self.selected_session.is_some();
        let title = self
            .selected_title()
            .unwrap_or("New conversation")
            .to_owned();
        let message_count = self.selected_message_count();

        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).size(20.0).color(TEXT).strong());
                let subtitle = session_subtitle(has_selection, message_count);
                ui.label(RichText::new(subtitle).size(11.5).color(TEXT_MUTED));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.busy { "Working" } else { "Local" };
                let dot = if self.busy { ACCENT } else { SUCCESS };
                status_pill(ui, dot, label);
            });
        });
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(10.0);

        let composer_height = 132.0;
        let transcript_height = (ui.available_height() - composer_height).max(180.0);

        if has_selection {
            if self.transcript_loading {
                transcript_loading_state(ui, transcript_height);
            } else if let Some(error) = self.transcript_error.clone() {
                if transcript_error_state(ui, &error, transcript_height) {
                    self.reload_transcript();
                }
            } else if self.transcript.is_empty() {
                transcript_empty_state(ui, transcript_height);
            } else {
                ScrollArea::vertical()
                    .id_salt("transcript")
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .max_height(transcript_height)
                    .show(ui, |ui| {
                        ui.add_space(2.0);
                        for message in &self.transcript {
                            render_message(ui, message);
                            ui.add_space(14.0);
                        }
                    });
            }
        } else if let Some(prompt) = welcome_state(ui, transcript_height) {
            self.prompt = prompt.to_owned();
        }

        ui.add_space(8.0);
        self.render_composer(ui);
    }

    fn render_composer(&mut self, ui: &mut Ui) {
        Frame::new()
            .fill(INPUT_BG)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(18)
            .inner_margin(Margin::symmetric(14, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    TextEdit::multiline(&mut self.prompt)
                        .hint_text("Message Erza...")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .font(FontId::new(14.5, FontFamily::Proportional))
                        .text_color(TEXT)
                        .frame(Frame::NONE)
                        .margin(Margin::ZERO),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Ctrl+Enter to send")
                            .size(11.0)
                            .color(TEXT_FAINT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_send = !self.busy && !self.prompt.trim().is_empty();
                        if self.busy {
                            ui.spinner();
                            ui.label(RichText::new("Sending").size(11.5).color(TEXT_MUTED));
                        } else if send_button(ui, can_send).clicked() && can_send {
                            self.submit();
                        }
                    });
                });
            });

        let submit_with_keyboard =
            ui.input(|input| input.key_pressed(egui::Key::Enter) && input.modifiers.ctrl);
        if submit_with_keyboard {
            self.submit();
        }
    }
}

impl eframe::App for ErzaUi {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [10.0 / 255.0, 11.0 / 255.0, 16.0 / 255.0, 1.0]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if !self.style_ready {
            configure_style(ui.ctx());
            self.style_ready = true;
        }
        self.receive_events();
        if Instant::now() >= self.next_refresh {
            let _ = self.commands.send(Command::Refresh);
            self.next_refresh = Instant::now() + Duration::from_secs(10);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));

        egui::Panel::top("top_bar")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show_inside(ui, |ui| self.render_top_bar(ui));

        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(300.0)
            .frame(
                Frame::new()
                    .fill(SIDEBAR)
                    .inner_margin(Margin::symmetric(16, 16)),
            )
            .show_inside(ui, |ui| self.render_sidebar(ui));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(28, 0)))
            .show_inside(ui, |ui| self.render_conversation(ui));

        draw_window_chrome(ui);
    }
}

fn draw_window_chrome(ui: &mut Ui) {
    let screen = ui.ctx().content_rect();
    let maximized = ui
        .ctx()
        .input(|input| input.viewport().maximized.unwrap_or(false));

    if !maximized {
        let edge = 6.0;
        let corner = 12.0;
        let entries = [
            (
                Rect::from_min_max(
                    egui::pos2(screen.left() + corner, screen.top()),
                    egui::pos2(screen.right() - corner, screen.top() + edge),
                ),
                egui::ResizeDirection::North,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.left() + corner, screen.bottom() - edge),
                    egui::pos2(screen.right() - corner, screen.bottom()),
                ),
                egui::ResizeDirection::South,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.left(), screen.top() + corner),
                    egui::pos2(screen.left() + edge, screen.bottom() - corner),
                ),
                egui::ResizeDirection::West,
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.right() - edge, screen.top() + corner),
                    egui::pos2(screen.right(), screen.bottom() - corner),
                ),
                egui::ResizeDirection::East,
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                Rect::from_min_max(
                    screen.left_top(),
                    egui::pos2(screen.left() + corner, screen.top() + corner),
                ),
                egui::ResizeDirection::NorthWest,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.right() - corner, screen.top()),
                    egui::pos2(screen.right(), screen.top() + corner),
                ),
                egui::ResizeDirection::NorthEast,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.left(), screen.bottom() - corner),
                    egui::pos2(screen.left() + corner, screen.bottom()),
                ),
                egui::ResizeDirection::SouthWest,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                Rect::from_min_max(
                    egui::pos2(screen.right() - corner, screen.bottom() - corner),
                    screen.right_bottom(),
                ),
                egui::ResizeDirection::SouthEast,
                egui::CursorIcon::ResizeNwSe,
            ),
        ];

        for (index, (rect, direction, cursor)) in entries.into_iter().enumerate() {
            let response = ui.interact(
                rect,
                ui.id().with(("window_resize", index)),
                Sense::click_and_drag(),
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(cursor);
            }
            if response.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }
    }

    ui.painter().rect_stroke(
        screen.shrink(0.5),
        0.0,
        Stroke::new(1.0_f32, Color32::from_rgb(56, 62, 86)),
        StrokeKind::Inside,
    );
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.faint_bg_color = SURFACE_2;
    visuals.code_bg_color = SURFACE_2;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(TEXT_MUTED);
    visuals.hyperlink_color = ACCENT_BRIGHT;
    visuals.error_fg_color = DANGER;
    visuals.warn_fg_color = WARNING;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(139, 108, 255, 90);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_BRIGHT);
    visuals.text_cursor.stroke = Stroke::new(2.0_f32, ACCENT_BRIGHT);

    let radius = CornerRadius::same(8);
    visuals.widgets.noninteractive.bg_fill = SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = SURFACE_HOVER;
    visuals.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, SELECTED_BORDER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = SELECTED_BG;
    visuals.widgets.active.weak_bg_fill = SELECTED_BG;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.open.bg_fill = SURFACE_HOVER;
    visuals.widgets.open.weak_bg_fill = SURFACE_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.corner_radius = radius;
    ctx.set_visuals(visuals);

    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.scroll.floating = true;
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.content_margin = Margin::same(6);
        style.text_styles.insert(
            egui::TextStyle::Body,
            FontId::new(14.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            FontId::new(22.0, FontFamily::Proportional),
        );
    });
}

fn paint_brand_mark(ui: &mut Ui, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    let radius = (size * 0.3) as u8;

    painter.rect_filled(rect, radius, Color32::from_rgb(39, 27, 78));
    let glow = rect.center() + egui::vec2(-size * 0.06, -size * 0.05);
    painter.circle_filled(
        glow,
        size * 0.31,
        Color32::from_rgba_unmultiplied(139, 108, 255, 150),
    );
    let pink = rect.center() + egui::vec2(size * 0.17, size * 0.16);
    painter.circle_filled(
        pink,
        size * 0.2,
        Color32::from_rgba_unmultiplied(227, 108, 255, 130),
    );
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 46)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "E",
        FontId::new(size * 0.42, FontFamily::Proportional),
        Color32::WHITE,
    );
    response
}

#[derive(Clone, Copy)]
enum WindowControl {
    Minimize,
    Maximize(bool),
    Close,
}

fn window_control(ui: &mut Ui, control: WindowControl) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34.0, 28.0), Sense::click());
    let label = match control {
        WindowControl::Minimize => "Minimize",
        WindowControl::Maximize(false) => "Maximize",
        WindowControl::Maximize(true) => "Restore",
        WindowControl::Close => "Close",
    };
    let response = response.on_hover_text(label);
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    if hovered {
        let fill = match control {
            WindowControl::Close => Color32::from_rgb(190, 62, 84),
            _ => SURFACE_HOVER,
        };
        painter.rect_filled(rect, 8.0, fill);
    }
    let color = if hovered {
        Color32::WHITE
    } else {
        TEXT_SECONDARY
    };
    let stroke = Stroke::new(1.5_f32, color);
    let center = rect.center();
    match control {
        WindowControl::Minimize => {
            painter.line_segment(
                [
                    center + egui::vec2(-5.0, 0.0),
                    center + egui::vec2(5.0, 0.0),
                ],
                stroke,
            );
        }
        WindowControl::Maximize(false) => {
            let square = Rect::from_center_size(center, egui::vec2(10.0, 10.0));
            painter.rect_stroke(square, 0.0, stroke, StrokeKind::Inside);
        }
        WindowControl::Maximize(true) => {
            let back = Rect::from_center_size(center + egui::vec2(2.0, -2.0), egui::vec2(9.0, 9.0));
            let front =
                Rect::from_center_size(center + egui::vec2(-2.0, 2.0), egui::vec2(9.0, 9.0));
            painter.rect_stroke(back, 0.0, stroke, StrokeKind::Inside);
            painter.rect_filled(front, 0.0, PANEL);
            painter.rect_stroke(front, 0.0, stroke, StrokeKind::Inside);
        }
        WindowControl::Close => {
            painter.line_segment(
                [
                    center + egui::vec2(-5.0, -5.0),
                    center + egui::vec2(5.0, 5.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    center + egui::vec2(5.0, -5.0),
                    center + egui::vec2(-5.0, 5.0),
                ],
                stroke,
            );
        }
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn status_style(status: &str, busy: bool) -> (Color32, String) {
    if busy {
        return (ACCENT, status.to_owned());
    }
    let lower = status.to_lowercase();
    let is_error = lower.contains("could not")
        || lower.contains("daemon returned")
        || lower.contains("invalid")
        || lower.contains("stopped");
    if is_error {
        (DANGER, status.to_owned())
    } else if lower.contains("connecting") {
        (WARNING, status.to_owned())
    } else {
        (SUCCESS, status.to_owned())
    }
}

fn status_pill(ui: &mut Ui, dot: Color32, text: &str) {
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        FontId::new(11.5, FontFamily::Proportional),
        TEXT_SECONDARY,
    );
    let width = 24.0 + galley.size().x + 14.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 26.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 13.0, SURFACE);
    painter.rect_stroke(
        rect,
        13.0,
        Stroke::new(1.0_f32, BORDER_SOFT),
        StrokeKind::Inside,
    );
    painter.circle_filled(egui::pos2(rect.left() + 12.0, rect.center().y), 3.5, dot);
    painter.galley(
        egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0),
        galley,
        TEXT_SECONDARY,
    );
}

fn primary_button(ui: &mut Ui, label: &str, width: f32, height: f32, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    let fill = if !enabled {
        SURFACE_2
    } else if response.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    let text_color = if enabled { ON_ACCENT } else { TEXT_FAINT };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, fill);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(13.0, FontFamily::Proportional),
        text_color,
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn secondary_button(ui: &mut Ui, label: &str, width: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let fill = if response.hovered() {
        SURFACE_HOVER
    } else {
        SURFACE
    };
    let border = if response.hovered() {
        SELECTED_BORDER
    } else {
        BORDER
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, fill);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::new(11.5, FontFamily::Proportional),
        TEXT_SECONDARY,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn send_button(ui: &mut Ui, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), sense);
    let fill = if !enabled {
        SURFACE_2
    } else if response.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    let arrow_color = if enabled { ON_ACCENT } else { TEXT_FAINT };
    let painter = ui.painter_at(rect);
    let center = rect.center();
    painter.circle_filled(center, 17.0, fill);
    let stroke = Stroke::new(2.0_f32, arrow_color);
    painter.line_segment(
        [
            center + egui::vec2(0.0, 6.0),
            center + egui::vec2(0.0, -6.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(0.0, -6.0),
            center + egui::vec2(-4.0, -2.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            center + egui::vec2(0.0, -6.0),
            center + egui::vec2(4.0, -2.0),
        ],
        stroke,
    );
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn session_card(ui: &mut Ui, session: &Session, selected: bool) -> Response {
    let fill = if selected { SELECTED_BG } else { SURFACE };
    let stroke = if selected {
        SELECTED_BORDER
    } else {
        BORDER_SOFT
    };
    let mut prepared = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 10))
        .begin(ui);
    {
        let ui = &mut prepared.content_ui;
        ui.set_width(ui.available_width());
        let title = if session.title.trim().is_empty() {
            "Untitled session"
        } else {
            session.title.as_str()
        };
        ui.add(Label::new(RichText::new(title).size(13.0).color(TEXT).strong()).truncate());
        ui.add_space(3.0);
        let meta = format!(
            "{} · {}",
            message_count_label(session.message_count),
            format_age(session.updated_at)
        );
        ui.add(Label::new(RichText::new(meta).size(10.5).color(TEXT_MUTED)));
    }
    let response = prepared.allocate_space(ui).interact(Sense::click());
    if response.hovered() && !selected {
        prepared.frame.fill = SURFACE_HOVER;
        prepared.frame.stroke = Stroke::new(1.0_f32, BORDER);
    }
    prepared.paint(ui);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(6.0);
    response
}

fn sidebar_empty_state(ui: &mut Ui, title: &str, detail: &str) {
    ui.add_space(20.0);
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(title)
                .size(12.5)
                .color(TEXT_SECONDARY)
                .strong(),
        );
        ui.add_space(3.0);
        ui.label(RichText::new(detail).size(11.0).color(TEXT_MUTED));
    });
}

fn paint_aurora(ui: &Ui, rect: Rect) {
    let painter = ui.painter_at(rect);
    painter.circle_filled(
        rect.right_top() + egui::vec2(-150.0, 70.0),
        320.0,
        Color32::from_rgba_unmultiplied(139, 108, 255, 11),
    );
    painter.circle_filled(
        rect.right_top() + egui::vec2(-20.0, 220.0),
        230.0,
        Color32::from_rgba_unmultiplied(227, 108, 255, 7),
    );
    painter.circle_filled(
        rect.left_bottom() + egui::vec2(120.0, -40.0),
        260.0,
        Color32::from_rgba_unmultiplied(95, 227, 209, 5),
    );
}

fn welcome_state(ui: &mut Ui, height: f32) -> Option<&'static str> {
    let mut picked = None;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space((height * 0.16).max(34.0));
            ui.horizontal(|ui| {
                let offset = ((ui.available_width() - 52.0) / 2.0).max(0.0);
                ui.add_space(offset);
                paint_brand_mark(ui, 52.0);
            });
            ui.add_space(16.0);
            ui.label(
                RichText::new("What are we working on?")
                    .size(26.0)
                    .color(TEXT)
                    .strong(),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Ask Erza anything. The conversation stays in this local profile.")
                    .size(13.5)
                    .color(TEXT_MUTED),
            );
            ui.add_space(22.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for prompt in WELCOME_PROMPTS {
                    if chip_button(ui, prompt).clicked() {
                        picked = Some(prompt);
                    }
                }
            });
        },
    );
    picked
}

fn chip_button(ui: &mut Ui, label: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::new(12.0, FontFamily::Proportional),
        TEXT_SECONDARY,
    );
    let width = galley.size().x + 24.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), Sense::click());
    let fill = if response.hovered() {
        SURFACE_HOVER
    } else {
        SURFACE
    };
    let border = if response.hovered() {
        SELECTED_BORDER
    } else {
        BORDER
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 15.0, fill);
    painter.rect_stroke(rect, 15.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    painter.galley(
        egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        TEXT_SECONDARY,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn transcript_loading_state(ui: &mut Ui, height: f32) {
    ScrollArea::vertical()
        .id_salt("transcript_loading")
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            let time = ui.input(|input| input.time) as f32;
            let pulse = 0.30 + 0.22 * (time * 2.0).sin().abs();
            let alpha = (pulse * 255.0) as u8;
            let fill = Color32::from_rgba_unmultiplied(35, 40, 58, alpha);
            for (fraction, row_height) in [
                (0.44, 14.0),
                (0.62, 12.0),
                (0.78, 12.0),
                (0.58, 12.0),
                (0.38, 14.0),
                (0.72, 12.0),
            ] {
                let width = (ui.available_width() * fraction).max(120.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, row_height), Sense::hover());
                ui.painter().rect_filled(rect, 7.0, fill);
                ui.add_space(10.0);
            }
        });
}

fn transcript_error_state(ui: &mut Ui, error: &str, height: f32) -> bool {
    let mut retry = false;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space((height * 0.22).max(36.0));
            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(42.0, 42.0), Sense::hover());
            let painter = ui.painter_at(icon_rect);
            painter.circle_filled(icon_rect.center(), 21.0, Color32::from_rgb(52, 27, 39));
            painter.text(
                icon_rect.center(),
                Align2::CENTER_CENTER,
                "!",
                FontId::new(20.0, FontFamily::Proportional),
                DANGER,
            );
            ui.add_space(12.0);
            ui.label(
                RichText::new("Could not load transcript")
                    .size(17.0)
                    .color(TEXT)
                    .strong(),
            );
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new(error).size(12.5).color(TEXT_MUTED)).wrap());
            ui.add_space(14.0);
            if secondary_button(ui, "Try again", 92.0, 32.0).clicked() {
                retry = true;
            }
        },
    );
    retry
}

fn transcript_empty_state(ui: &mut Ui, height: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space((height * 0.26).max(42.0));
            ui.label(
                RichText::new("No messages yet")
                    .size(18.0)
                    .color(TEXT)
                    .strong(),
            );
            ui.add_space(5.0);
            ui.label(
                RichText::new("Send a prompt below to start this conversation.")
                    .size(13.0)
                    .color(TEXT_MUTED),
            );
        },
    );
}

fn render_message(ui: &mut Ui, message: &MessageItem) {
    let content = message.content.as_deref().unwrap_or("").trim();
    match message.role.as_str() {
        "user" => render_user_message(ui, content),
        "assistant" => render_assistant_message(ui, message, content),
        "tool" => render_tool_message(ui, message, content),
        "system" => render_system_message(ui, content),
        _ => render_assistant_message(ui, message, content),
    }
}

fn render_user_message(ui: &mut Ui, content: &str) {
    if content.is_empty() {
        return;
    }
    let max_width = (ui.available_width() * 0.72).max(180.0);
    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
        Frame::new()
            .fill(USER_BUBBLE)
            .stroke(Stroke::new(1.0_f32, USER_BORDER))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_max_width(max_width);
                ui.add(Label::new(RichText::new(content).size(14.0).color(TEXT)).wrap());
            });
    });
}

fn render_assistant_message(ui: &mut Ui, message: &MessageItem, content: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        paint_assistant_avatar(ui, 28.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Erza")
                        .size(12.0)
                        .color(ACCENT_BRIGHT)
                        .strong(),
                );
                ui.label(RichText::new("assistant").size(10.5).color(TEXT_FAINT));
            });
            if !content.is_empty() {
                Frame::new()
                    .fill(ASSISTANT_BG)
                    .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(14, 11))
                    .show(ui, |ui| {
                        ui.set_max_width((ui.available_width() * 0.84).max(220.0));
                        ui.add(Label::new(RichText::new(content).size(14.0).color(TEXT)).wrap());
                    });
            }
            if !message.tool_calls.is_empty() {
                render_tool_calls(ui, &message.tool_calls);
            }
        });
    });
}

fn render_tool_message(ui: &mut Ui, message: &MessageItem, content: &str) {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let label = message
                .name
                .as_deref()
                .map(|name| format!("tool · {name}"))
                .unwrap_or_else(|| "tool".to_owned());
            ui.label(RichText::new(label).size(11.0).color(WARNING).strong());
            if !content.is_empty() {
                ui.add_space(3.0);
                ui.add(Label::new(RichText::new(content).size(13.0).color(TEXT_SECONDARY)).wrap());
            }
        });
}

fn render_system_message(ui: &mut Ui, content: &str) {
    if content.is_empty() {
        return;
    }
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(content).size(11.5).color(TEXT_FAINT));
    });
}

fn render_tool_calls(ui: &mut Ui, tool_calls: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        for tool in tool_calls {
            Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, BORDER_SOFT))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(RichText::new(tool).size(10.5).color(WARNING));
                });
        }
    });
}

fn paint_assistant_avatar(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    painter.circle_filled(center, size * 0.5, Color32::from_rgb(45, 32, 86));
    painter.circle_stroke(center, size * 0.5, Stroke::new(1.0_f32, SELECTED_BORDER));
    painter.circle_filled(
        center + egui::vec2(size * 0.22, size * 0.2),
        size * 0.14,
        ACCENT_TEAL,
    );
    painter.text(
        center,
        Align2::CENTER_CENTER,
        "E",
        FontId::new(size * 0.44, FontFamily::Proportional),
        Color32::WHITE,
    );
}

fn session_subtitle(has_selection: bool, message_count: i64) -> String {
    if has_selection {
        format!("{} · Local session", message_count_label(message_count))
    } else {
        "Start a local session with Erza".to_owned()
    }
}

fn message_count_label(count: i64) -> String {
    if count == 1 {
        "1 message".to_owned()
    } else {
        format!("{count} messages")
    }
}

fn format_age(timestamp: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    format_age_at(timestamp, now)
}

fn format_age_at(timestamp: i64, now: i64) -> String {
    let age = now.saturating_sub(timestamp);
    if age < 45 {
        "just now".to_owned()
    } else if age < 3600 {
        format!("{}m ago", age / 60)
    } else if age < 86_400 {
        format!("{}h ago", age / 3600)
    } else {
        format!("{}d ago", age / 86_400)
    }
}

fn spawn_daemon_worker(
    daemon_url: String,
    token: Option<String>,
    commands: Receiver<Command>,
    events: Sender<Event>,
) {
    thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = events.send(Event::Sessions(Err(format!(
                    "Could not start HTTP runtime: {error}"
                ))));
                return;
            }
        };
        let client = reqwest::Client::new();
        while let Ok(command) = commands.recv() {
            match command {
                Command::Refresh => {
                    let result =
                        runtime.block_on(fetch_sessions(&client, &daemon_url, token.as_deref()));
                    let _ = events.send(Event::Sessions(result));
                }
                Command::Run { session_id, prompt } => {
                    let result = runtime.block_on(run_prompt(
                        &client,
                        &daemon_url,
                        token.as_deref(),
                        session_id.as_deref(),
                        &prompt,
                    ));
                    let _ = events.send(Event::Run(result));
                }
                Command::LoadMessages { session_id } => {
                    let result = runtime.block_on(fetch_messages(
                        &client,
                        &daemon_url,
                        token.as_deref(),
                        &session_id,
                    ));
                    let _ = events.send(Event::Messages { session_id, result });
                }
            }
        }
    });
}

fn resolve_daemon_url(env_value: Option<String>) -> String {
    env_value.unwrap_or_else(|| DEFAULT_DAEMON_URL.to_owned())
}

fn daemon_endpoint(daemon_url: &str, path: &str) -> String {
    let base = daemon_url.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    format!("{base}/{path}")
}

fn decode_sessions(body: &[u8]) -> Result<Vec<Session>, String> {
    serde_json::from_slice::<SessionsResponse>(body)
        .map(|body| body.sessions)
        .map_err(|error| format!("Invalid sessions response: {error}"))
}

fn decode_run_response(body: &[u8]) -> Result<RunResponse, String> {
    serde_json::from_slice::<RunResponse>(body)
        .map_err(|error| format!("Invalid run response: {error}"))
}

fn decode_messages(body: &[u8]) -> Result<Vec<MessageItem>, String> {
    serde_json::from_slice::<MessagesResponse>(body)
        .map(|body| body.messages)
        .map_err(|error| format!("Invalid messages response: {error}"))
}

async fn fetch_sessions(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
) -> Result<Vec<Session>, String> {
    let response = authorized(client.get(daemon_endpoint(daemon_url, "sessions")), token)
        .send()
        .await
        .map_err(|error| format!("Could not reach daemon: {error}"))?;
    let response = checked_response(response).await?;
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("Invalid sessions response: {error}"))?;
    decode_sessions(&body)
}

async fn run_prompt(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
    session_id: Option<&str>,
    prompt: &str,
) -> Result<RunResponse, String> {
    let body = RunRequest { session_id, prompt };
    let response = authorized(client.post(daemon_endpoint(daemon_url, "run")), token)
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("Could not reach daemon: {error}"))?;
    let response = checked_response(response).await?;
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("Invalid run response: {error}"))?;
    decode_run_response(&body)
}

async fn fetch_messages(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
    session_id: &str,
) -> Result<Vec<MessageItem>, String> {
    let response = authorized(
        client.get(daemon_endpoint(
            daemon_url,
            &format!("sessions/{session_id}/messages"),
        )),
        token,
    )
    .send()
    .await
    .map_err(|error| format!("Could not reach daemon: {error}"))?;
    let response = checked_response(response).await?;
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("Invalid messages response: {error}"))?;
    decode_messages(&body)
}

fn authorized(request: reqwest::RequestBuilder, token: Option<&str>) -> reqwest::RequestBuilder {
    if let Some(token) = token {
        request.header("x-erza-token", token)
    } else {
        request
    }
}

async fn checked_response(response: reqwest::Response) -> Result<reqwest::Response, String> {
    if response.status().is_success() {
        Ok(response)
    } else {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        Err(format!("Daemon returned {status}: {body}"))
    }
}

fn main() -> ExitCode {
    if let Some(reason) = ui_launch_block_reason() {
        eprintln!("Erza UI unavailable: {reason}.");
        eprintln!("Starting the Erza CLI instead.");
        return run_cli_fallback();
    }

    let daemon_url = resolve_daemon_url(env::var("ERZA_DAEMON_URL").ok());
    let token = env::var("ERZA_DAEMON_TOKEN").ok();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([900.0, 600.0])
            .with_decorations(false),
        ..Default::default()
    };
    match eframe::run_native(
        "Erza Local Console",
        options,
        Box::new(move |_creation_context| Ok(Box::new(ErzaUi::new(daemon_url, token)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Erza UI could not start: {error}");
            eprintln!("Starting the Erza CLI instead.");
            run_cli_fallback()
        }
    }
}

/// Returns `Some(reason)` when there is no usable desktop session and the
/// launcher should hand off to the CLI/daemon instead of initializing eframe.
fn ui_launch_block_reason() -> Option<String> {
    if env::var_os("ERZA_UI_FORCE_UI").is_some() {
        return None;
    }
    if env::var_os("ERZA_UI_FORCE_CLI").is_some() {
        return Some("ERZA_UI_FORCE_CLI is set".to_owned());
    }

    #[cfg(target_os = "linux")]
    if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_none() {
        return Some("no graphical display (DISPLAY/WAYLAND_DISPLAY is unset)".to_owned());
    }

    #[cfg(target_os = "windows")]
    if env::var("SESSIONNAME")
        .map(|session| session.eq_ignore_ascii_case("Services"))
        .unwrap_or(false)
    {
        return Some("Windows is running in a non-interactive service session".to_owned());
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    return Some("this operating system does not support the Erza desktop UI".to_owned());

    None
}

fn resolve_cli_binary(
    explicit: Option<PathBuf>,
    current_exe: Option<&Path>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path) = explicit {
        if is_file(&path) {
            return Some(path);
        }
    }

    let parent = current_exe?.parent()?;
    for name in ["erza.exe", "erza"] {
        let candidate = parent.join(name);
        if is_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn find_cli_binary() -> Option<PathBuf> {
    resolve_cli_binary(
        env::var_os("ERZA_UI_CLI").map(PathBuf::from),
        env::current_exe().ok().as_deref(),
        |path| path.is_file(),
    )
}

fn cli_program_path(resolved: Option<PathBuf>, is_windows: bool) -> PathBuf {
    resolved.unwrap_or_else(|| PathBuf::from(if is_windows { "erza.exe" } else { "erza" }))
}

fn forwarded_cli_args<I>(args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = OsString>,
{
    args.into_iter().skip(1).collect()
}

fn run_cli_fallback() -> ExitCode {
    let mut command =
        std::process::Command::new(cli_program_path(find_cli_binary(), cfg!(windows)));
    command.args(forwarded_cli_args(env::args_os()));
    match command.status() {
        Ok(status) => {
            let code = status.code().unwrap_or(1).clamp(0, 255) as u8;
            ExitCode::from(code)
        }
        Err(error) => {
            eprintln!("Erza CLI could not be started: {error}");
            eprintln!("Install the `erza` CLI or run `cargo run -p erza-cli -- --help`.");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_cli_exists(path: &Path) -> bool {
        path == Path::new("override/erza")
            || path == Path::new("bin/erza.exe")
            || path == Path::new("linux/erza")
    }

    #[test]
    fn resolves_daemon_url_default_and_override() {
        assert_eq!(resolve_daemon_url(None), DEFAULT_DAEMON_URL);
        assert_eq!(
            resolve_daemon_url(Some("http://127.0.0.1:5000".to_owned())),
            "http://127.0.0.1:5000"
        );
        // An explicitly set empty value is preserved (matching env::var behavior).
        assert_eq!(resolve_daemon_url(Some(String::new())), "");
    }

    #[test]
    fn builds_daemon_endpoints_without_double_slashes() {
        assert_eq!(
            daemon_endpoint("http://127.0.0.1:4319", "sessions"),
            "http://127.0.0.1:4319/sessions"
        );
        assert_eq!(
            daemon_endpoint("http://127.0.0.1:4319///", "/run"),
            "http://127.0.0.1:4319/run"
        );
        assert_eq!(
            daemon_endpoint(
                "http://host/base/",
                &format!("sessions/{}/messages", "session-1")
            ),
            "http://host/base/sessions/session-1/messages"
        );
    }

    #[test]
    fn serializes_run_request() {
        let existing = RunRequest {
            session_id: Some("session-1"),
            prompt: "hello",
        };
        assert_eq!(
            serde_json::to_value(existing).unwrap(),
            serde_json::json!({"session_id": "session-1", "prompt": "hello"})
        );
        let fresh = RunRequest {
            session_id: None,
            prompt: "start",
        };
        assert_eq!(
            serde_json::to_value(fresh).unwrap(),
            serde_json::json!({"session_id": null, "prompt": "start"})
        );
    }

    #[test]
    fn decodes_daemon_json_responses() {
        let sessions = decode_sessions(
            br#"{"sessions":[{"id":"s1","title":"First","message_count":2,"updated_at":1700000000}]}"#,
        )
        .unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "s1");
        assert_eq!(sessions[0].title, "First");
        assert_eq!(sessions[0].message_count, 2);
        assert_eq!(sessions[0].updated_at, 1_700_000_000);

        let run = decode_run_response(br#"{"session_id":"s1"}"#).unwrap();
        assert_eq!(run.session_id, "s1");

        let messages = decode_messages(
            br#"{"messages":[
                {"role":"user","content":"hi"},
                {"role":"assistant","content":null,"name":"Erza","tool_calls":["search","read"]},
                {"role":"tool","content":"result","name":"search"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content.as_deref(), Some("hi"));
        assert!(messages[1].content.is_none());
        assert_eq!(messages[1].name.as_deref(), Some("Erza"));
        assert_eq!(messages[1].tool_calls, vec!["search", "read"]);
        assert_eq!(messages[2].name.as_deref(), Some("search"));

        assert!(decode_sessions(br#"{"other":[]}"#)
            .unwrap_err()
            .starts_with("Invalid sessions response:"));
        assert!(decode_run_response(br#"{"session_id":42}"#)
            .unwrap_err()
            .starts_with("Invalid run response:"));
        assert!(decode_messages(b"not json")
            .unwrap_err()
            .starts_with("Invalid messages response:"));
    }

    #[test]
    fn formats_transcript_and_session_labels() {
        assert_eq!(message_count_label(0), "0 messages");
        assert_eq!(message_count_label(1), "1 message");
        assert_eq!(message_count_label(12), "12 messages");
        assert_eq!(
            session_subtitle(false, 0),
            "Start a local session with Erza"
        );
        assert_eq!(session_subtitle(true, 1), "1 message · Local session");
        assert_eq!(session_subtitle(true, 3), "3 messages · Local session");

        let now = 100_000;
        assert_eq!(format_age_at(now, now), "just now");
        assert_eq!(format_age_at(now - 44, now), "just now");
        assert_eq!(format_age_at(now + 500, now), "just now");
        assert_eq!(format_age_at(now - 60, now), "1m ago");
        assert_eq!(format_age_at(now - 3_599, now), "59m ago");
        assert_eq!(format_age_at(now - 3_600, now), "1h ago");
        assert_eq!(format_age_at(now - 86_399, now), "23h ago");
        assert_eq!(format_age_at(now - 86_400, now), "1d ago");
        assert_eq!(format_age_at(now - 200_000, now), "2d ago");
    }

    #[test]
    fn classifies_status_styles() {
        assert_eq!(
            status_style("Running prompt.", true),
            (ACCENT, "Running prompt.".to_owned())
        );
        assert_eq!(status_style("Connecting to Erza daemon.", false).0, WARNING);
        assert_eq!(status_style("Daemon returned 500: boom", false).0, DANGER);
        assert_eq!(status_style("Could not reach daemon", false).0, DANGER);
        assert_eq!(status_style("3 session(s)", false).0, SUCCESS);
    }

    #[test]
    fn resolves_cli_binary_override_and_sibling_fallbacks() {
        assert_eq!(
            resolve_cli_binary(
                Some(PathBuf::from("override/erza")),
                Some(Path::new("bin/erza-ui")),
                fake_cli_exists,
            ),
            Some(PathBuf::from("override/erza"))
        );
        // Missing override falls back to a sibling erza.exe.
        assert_eq!(
            resolve_cli_binary(
                Some(PathBuf::from("missing/erza")),
                Some(Path::new("bin/erza-ui")),
                fake_cli_exists,
            ),
            Some(PathBuf::from("bin/erza.exe"))
        );
        // Without a sibling exe, the unix sibling name is used.
        assert_eq!(
            resolve_cli_binary(None, Some(Path::new("linux/erza-ui")), fake_cli_exists),
            Some(PathBuf::from("linux/erza"))
        );
        assert_eq!(
            resolve_cli_binary(None, Some(Path::new("empty/erza-ui")), fake_cli_exists),
            None
        );
        assert_eq!(resolve_cli_binary(None, None, fake_cli_exists), None);
    }

    #[test]
    fn selects_cli_program_and_forwards_arguments() {
        assert_eq!(
            cli_program_path(Some(PathBuf::from("custom/erza")), true),
            PathBuf::from("custom/erza")
        );
        assert_eq!(cli_program_path(None, true), PathBuf::from("erza.exe"));
        assert_eq!(cli_program_path(None, false), PathBuf::from("erza"));

        let forwarded = forwarded_cli_args(
            ["erza-ui", "daemon", "--data-dir", "profile"]
                .into_iter()
                .map(OsString::from),
        );
        assert_eq!(
            forwarded,
            vec![
                OsString::from("daemon"),
                OsString::from("--data-dir"),
                OsString::from("profile"),
            ]
        );
        assert!(forwarded_cli_args(std::iter::empty::<OsString>()).is_empty());
        assert!(forwarded_cli_args([OsString::from("erza-ui")]).is_empty());
    }
}
