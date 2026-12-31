use std::{
    env,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use serde::{Deserialize, Serialize};

const DEFAULT_DAEMON_URL: &str = "http://127.0.0.1:4319";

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
    prompt: String,
    transcript: Vec<MessageItem>,
    transcript_session: Option<String>,
    transcript_loading: bool,
    transcript_error: Option<String>,
    status: String,
    busy: bool,
    next_refresh: Instant,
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
            prompt: String::new(),
            transcript: Vec::new(),
            transcript_session: None,
            transcript_loading: false,
            transcript_error: None,
            status: "Connecting to Erza daemon…".into(),
            busy: false,
            next_refresh: Instant::now() + Duration::from_secs(10),
        }
    }

    fn submit(&mut self) {
        let prompt = self.prompt.trim().to_owned();
        if prompt.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.status = "Running prompt…".into();
        let command = Command::Run {
            session_id: self.selected_session.clone(),
            prompt,
        };
        if self.commands.send(command).is_err() {
            self.busy = false;
            self.status = "Daemon worker stopped".into();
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
                    // kick off transcript load for this new session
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
                    // only apply transcript if it matches the currently selected session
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
}

impl eframe::App for ErzaUi {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive_events();
        if Instant::now() >= self.next_refresh {
            let _ = self.commands.send(Command::Refresh);
            self.next_refresh = Instant::now() + Duration::from_secs(10);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));

        ui.horizontal(|ui| {
            ui.heading("Erza");
            ui.label("Local agent console");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(&self.status);
            });
        });
        ui.separator();
        ui.columns(2, |columns| {
            columns[0].set_min_width(240.0);
            {
                let ui = &mut columns[0];
                ui.horizontal(|ui| {
                    ui.heading("Sessions");
                    if ui.button("↻").on_hover_text("Refresh sessions").clicked() {
                        let _ = self.commands.send(Command::Refresh);
                    }
                });
                if ui.button("＋ New session").clicked() {
                    self.selected_session = None;
                    self.transcript = Vec::new();
                    self.transcript_session = None;
                    self.transcript_loading = false;
                    self.transcript_error = None;
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for session in &self.sessions {
                        let selected = self.selected_session.as_deref() == Some(&session.id);
                        let label = format!(
                            "{}\n{} messages · {}",
                            session.title, session.message_count, session.updated_at
                        );
                        if ui.selectable_label(selected, label).clicked() {
                            self.selected_session = Some(session.id.clone());
                            self.transcript = Vec::new();
                            self.transcript_session = Some(session.id.clone());
                            self.transcript_loading = true;
                            self.transcript_error = None;
                            let _ = self.commands.send(Command::LoadMessages {
                                session_id: session.id.clone(),
                            });
                        }
                    }
                    if self.sessions.is_empty() {
                        ui.weak("No sessions yet. Send a prompt to create one.");
                    }
                });
            }
            {
                let ui = &mut columns[1];
                ui.heading("Conversation");
                ui.add_space(8.0);
                if self.selected_session.is_none() {
                    ui.weak("New session");
                } else {
                    ui.weak(format!(
                        "Session {}",
                        self.selected_session.as_deref().unwrap_or_default()
                    ));
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(ui.available_height() - 150.0)
                    .show(ui, |ui| {
                        if self.transcript_loading {
                            ui.weak("Loading transcript…");
                        } else if let Some(ref err) = self.transcript_error {
                            ui.label(format!("Error loading transcript: {err}"));
                        } else if self.transcript.is_empty() {
                            if self.selected_session.is_none() {
                                ui.weak("New session. Send a prompt to create one.");
                            } else {
                                ui.weak("No messages in this session yet.");
                            }
                        } else {
                            for msg in &self.transcript {
                                let role = &msg.role;
                                // Role header with simple color hint
                                let (role_color, _text_color) = match role.as_str() {
                                    "user" => (
                                        egui::Color32::from_rgb(100, 149, 237),
                                        egui::Color32::WHITE,
                                    ),
                                    "assistant" => (
                                        egui::Color32::from_rgb(80, 200, 120),
                                        egui::Color32::WHITE,
                                    ),
                                    "tool" => (
                                        egui::Color32::from_rgb(220, 160, 60),
                                        egui::Color32::WHITE,
                                    ),
                                    "system" => (
                                        egui::Color32::from_rgb(180, 180, 180),
                                        egui::Color32::BLACK,
                                    ),
                                    _ => (egui::Color32::GRAY, egui::Color32::WHITE),
                                };
                                ui.group(|ui| {
                                    // Role badge, with tool name for tool messages
                                    let role_text = if role == "tool" {
                                        if let Some(name) = &msg.name {
                                            format!("tool {name}:")
                                        } else {
                                            "tool:".to_string()
                                        }
                                    } else {
                                        format!("{role}:")
                                    };
                                    ui.colored_label(role_color, role_text);
                                    // Content
                                    if let Some(content) = &msg.content {
                                        if !content.is_empty() {
                                            ui.label(content);
                                        }
                                    }
                                    // Tool calls (assistant requests)
                                    if !msg.tool_calls.is_empty() {
                                        let names: String = msg.tool_calls.join(", ");
                                        ui.label(format!("[tool call] {names}"));
                                    }
                                });
                                ui.add_space(4.0);
                            }
                        }
                    });
                ui.separator();
                ui.add(
                    egui::TextEdit::multiline(&mut self.prompt)
                        .hint_text("Message Erza…")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    let send = ui
                        .add_enabled(!self.busy, egui::Button::new("Send"))
                        .clicked();
                    if send
                        || (ui.input(|input| {
                            input.key_pressed(egui::Key::Enter) && input.modifiers.ctrl
                        }))
                    {
                        self.submit();
                    }
                    if self.busy {
                        ui.spinner();
                    }
                    ui.weak("Ctrl+Enter to send");
                });
            }
        });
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

async fn fetch_sessions(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
) -> Result<Vec<Session>, String> {
    let response = authorized(
        client.get(format!("{}/sessions", daemon_url.trim_end_matches('/'))),
        token,
    )
    .send()
    .await
    .map_err(|error| format!("Could not reach daemon: {error}"))?;
    let response = checked_response(response).await?;
    response
        .json::<SessionsResponse>()
        .await
        .map(|body| body.sessions)
        .map_err(|error| format!("Invalid sessions response: {error}"))
}

async fn run_prompt(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
    session_id: Option<&str>,
    prompt: &str,
) -> Result<RunResponse, String> {
    let body = RunRequest { session_id, prompt };
    let response = authorized(
        client.post(format!("{}/run", daemon_url.trim_end_matches('/'))),
        token,
    )
    .json(&body)
    .send()
    .await
    .map_err(|error| format!("Could not reach daemon: {error}"))?;
    checked_response(response)
        .await?
        .json::<RunResponse>()
        .await
        .map_err(|error| format!("Invalid run response: {error}"))
}

async fn fetch_messages(
    client: &reqwest::Client,
    daemon_url: &str,
    token: Option<&str>,
    session_id: &str,
) -> Result<Vec<MessageItem>, String> {
    let response = authorized(
        client.get(format!(
            "{}/sessions/{}/messages",
            daemon_url.trim_end_matches('/'),
            session_id
        )),
        token,
    )
    .send()
    .await
    .map_err(|error| format!("Could not reach daemon: {error}"))?;
    let response = checked_response(response).await?;
    let body = response
        .json::<MessagesResponse>()
        .await
        .map_err(|error| format!("Invalid messages response: {error}"))?;
    Ok(body.messages)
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

fn main() -> eframe::Result {
    let daemon_url = env::var("ERZA_DAEMON_URL").unwrap_or_else(|_| DEFAULT_DAEMON_URL.into());
    let token = env::var("ERZA_DAEMON_TOKEN").ok();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1050.0, 700.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Erza Local Console",
        options,
        Box::new(move |_creation_context| Ok(Box::new(ErzaUi::new(daemon_url, token)))),
    )
}
