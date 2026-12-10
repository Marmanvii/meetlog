extern crate gpui_kit as gpui;

use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::sidebar::{
    Sidebar, SidebarCollapsible, SidebarFooter, SidebarItem, SidebarMenu, SidebarMenuItem,
    SidebarToggleButton,
};
use gpui_kit::component::TitleBar;
use gpui_kit::component::*;
use gpui_kit::*;
use meetlog::config::Config;
use meetlog::meeting::{self, Meeting};
use meetlog::preflight;
use meetlog::session::{self, Session};
use meetlog::stream::{self, Handle, Line};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq)]
enum Route {
    Meetings,
    Meeting(PathBuf),
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Transcript,
    Notes,
    Summary,
}

struct Open {
    path: PathBuf,
    meeting: Meeting,
}

struct Meetlog {
    config: Config,
    endpoint: Entity<InputState>,
    query: Entity<InputState>,
    title_input: Option<Entity<InputState>>,
    subscriptions: Vec<Subscription>,
    status: String,
    settings: Option<&'static str>,
    level: f32,
    lines: Vec<Line>,
    handle: Option<Handle>,
    session: Option<Session>,
    sessions: Vec<session::Entry>,
    viewing: Option<Open>,
    route: Route,
    live: bool,
    started: Option<Instant>,
    tab: Tab,
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn when(name: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = name.split('-').collect();
    if parts.len() >= 4 {
        let month = parts[1].parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1)));
        let time = parts[3];
        if let (Some(month), true) = (month, time.len() >= 4) {
            return format!("{month} {}, {}:{}", parts[2], &time[0..2], &time[2..4]);
        }
    }
    name.to_string()
}

fn title_of(entry: &session::Entry) -> String {
    if entry.title.is_empty() {
        entry.name.clone()
    } else {
        entry.title.clone()
    }
}

fn level_bar(level: f32, cx: &mut Context<Meetlog>) -> impl IntoElement {
    div()
        .w(px(64.))
        .h(px(6.))
        .rounded_full()
        .bg(cx.theme().muted)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(cx.theme().primary)
                .w(px(64. * level.clamp(0.0, 1.0))),
        )
}

impl Meetlog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = Config::load();
        let endpoint = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(config.base_url.clone())
                .placeholder("http://127.0.0.1:8477/v1")
        });
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = vec![
            cx.subscribe_in(&query, window, {
                let query = query.clone();
                move |this, _, event: &InputEvent, _window, cx| {
                    if let InputEvent::Change = event {
                        let text = query.read(cx).value().to_string();
                        this.sessions = session::search(&text);
                        cx.notify();
                    }
                }
            }),
            cx.subscribe_in(&endpoint, window, {
                let endpoint = endpoint.clone();
                move |this, _, event: &InputEvent, _window, cx| {
                    if let InputEvent::Change = event {
                        this.config.base_url = endpoint.read(cx).value().to_string();
                        this.config.save();
                    }
                }
            }),
        ];
        Self {
            config,
            endpoint,
            query,
            title_input: None,
            subscriptions,
            status: "Stopped".to_string(),
            settings: None,
            level: 0.0,
            lines: Vec::new(),
            handle: None,
            session: None,
            sessions: session::list(),
            viewing: None,
            route: Route::Meetings,
            live: false,
            started: None,
            tab: Tab::Transcript,
        }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.config.ui.sidebar_collapsed = !self.config.ui.sidebar_collapsed;
        self.config.save();
        cx.notify();
    }

    fn open(&mut self, entry: session::Entry, window: &mut Window, cx: &mut Context<Self>) {
        let title = title_of(&entry);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let path = entry.path.clone();
        let subscription =
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _window, cx| {
                if let InputEvent::Change = event {
                    let title = this
                        .title_input
                        .as_ref()
                        .map(|input| input.read(cx).value().to_string())
                        .unwrap_or_default();
                    if let Err(err) = session::set_title(&path, &title) {
                        eprintln!("title: {err:#}");
                    }
                    this.sessions = session::list();
                    cx.notify();
                }
            });
        self.subscriptions.push(subscription);
        self.title_input = Some(input);
        self.viewing = Some(Open {
            path: entry.path.clone(),
            meeting: meeting::read(&entry.path).unwrap_or_default(),
        });
        self.tab = Tab::Transcript;
        self.route = Route::Meeting(entry.path);
        self.live = false;
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.handle.is_some() {
            self.live = true;
            cx.notify();
            return;
        }
        let base = self.config.base_url.clone();
        self.status = "Checking the endpoint, permissions and input…".to_string();
        self.settings = None;
        cx.notify();
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let report = cx
                    .background_executor()
                    .spawn(async move { preflight::run(&base) })
                    .await;
                this.update(&mut cx, |this, cx| {
                    if report.ok() {
                        this.begin(cx);
                    } else {
                        eprintln!("preflight: {}", report.summary());
                        this.status = report.summary();
                        this.settings = report.fix();
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        let (handle, lines) = match stream::start(self.config.base_url.clone()) {
            Ok(pair) => pair,
            Err(err) => {
                self.status = format!("Could not start: {err:#}");
                cx.notify();
                return;
            }
        };
        let session = match Session::create() {
            Ok(session) => session,
            Err(err) => {
                self.status = format!("Could not create the note: {err:#}");
                cx.notify();
                return;
            }
        };
        self.handle = Some(handle);
        self.meter(cx);
        self.status = format!("Listening, writing {}", session.file_name());
        self.session = Some(session);
        self.lines.clear();
        self.viewing = None;
        self.title_input = None;
        self.live = true;
        self.started = Some(Instant::now());
        cx.notify();
        pump(lines, cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let path = self.session.as_ref().map(|s| s.path().to_path_buf());
        if let Some(handle) = self.handle.take() {
            handle.stop();
        }
        self.session = None;
        self.sessions = session::list();
        self.status = "Stopped".to_string();
        self.started = None;
        self.live = false;
        if let Some(path) = path {
            self.route = Route::Meeting(path.clone());
            self.viewing = Some(Open {
                path: path.clone(),
                meeting: meeting::read(&path).unwrap_or_default(),
            });
            self.tab = Tab::Summary;
        }
        cx.notify();
    }

    fn meter(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let finished = this
                        .update(&mut cx, |this, cx| {
                            if this.handle.is_none() {
                                return true;
                            }
                            this.level = handle.level();
                            cx.notify();
                            false
                        })
                        .unwrap_or(true);
                    if finished {
                        break;
                    }
                }
            }
        })
        .detach();
    }

    fn autostart(&mut self, cx: &mut Context<Self>) {
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                this.update(&mut cx, |this, cx| this.start(cx)).ok();
            }
        })
        .detach();
    }

    fn sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.config.ui.sidebar_collapsed;
        let route = self.route.clone();

        let mut header = div().v_flex().gap_2().px_3().py_2().child(
            div()
                .h_flex()
                .gap_2()
                .items_center()
                .child(
                    SidebarToggleButton::new()
                        .collapsed(collapsed)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
                )
                .children((!collapsed).then(|| Label::new("Meetlog").text_lg())),
        );
        if !collapsed {
            header = header.child(Input::new(&self.query).cleanable(true));
        }

        let mut items = vec![SidebarMenuItem::new("New meeting")
            .id("new-meeting")
            .icon(IconName::Plus)
            .on_click(cx.listener(|this, _, _, cx| this.start(cx)))];
        if self.handle.is_some() {
            items.push(
                SidebarMenuItem::new("Live")
                    .id("live")
                    .icon(IconName::Mic)
                    .active(self.live)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.live = true;
                        cx.notify();
                    })),
            );
        }
        items.push(
            SidebarMenuItem::new("Meetings")
                .id("meetings")
                .icon(IconName::Inbox)
                .active(!self.live && route == Route::Meetings)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route = Route::Meetings;
                    this.live = false;
                    cx.notify();
                })),
        );
        for entry in self.sessions.iter().take(6) {
            let path = entry.path.clone();
            let active = !self.live && route == Route::Meeting(path.clone());
            items.push(
                SidebarMenuItem::new(title_of(entry))
                    .id(format!("recent-{}", entry.name))
                    .icon(IconName::FileText)
                    .active(active)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(entry) = this
                            .sessions
                            .iter()
                            .find(|candidate| candidate.path == path)
                            .cloned()
                        {
                            this.open(entry, window, cx);
                        }
                    })),
            );
        }

        Sidebar::new("nav")
            .w(px(240.))
            .h_full()
            .collapsible(SidebarCollapsible::Icon)
            .collapsed(collapsed)
            .header(header)
            .child(SidebarMenu::new().children(items))
            .footer(
                SidebarFooter::new().collapsed(collapsed).child(
                    SidebarMenuItem::new("Settings")
                        .id("settings")
                        .icon(IconName::Settings)
                        .collapsed(collapsed)
                        .active(!self.live && route == Route::Settings)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.route = Route::Settings;
                            this.live = false;
                            cx.notify();
                        }))
                        .render("settings-footer", window, cx),
                ),
            )
    }

    fn header(&self, title: impl Into<String>, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h_flex()
            .gap_3()
            .items_center()
            .child(Label::new(title.into()).text_lg())
            .child(div().flex_1())
            .child(Label::new(self.status.clone()).text_sm())
            .children(self.settings.map(|url| {
                Button::new("fix")
                    .label("Open Settings")
                    .on_click(move |_, _, _| {
                        let _ = std::process::Command::new("open").arg(url).spawn();
                    })
            }))
    }

    fn live_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.started.map(|at| at.elapsed().as_secs_f64()).unwrap_or(0.0);
        let mut rows = div().v_flex().gap_2();
        if self.lines.is_empty() {
            rows = rows.child(Label::new("Waiting for speech."));
        }
        for line in &self.lines {
            rows = rows.child(line_row(line.channel, line.at, &line.text, cx));
        }
        div()
            .v_flex()
            .gap_3()
            .p_6()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .child(Label::new(clock(elapsed)).text_xl())
                    .child(level_bar(self.level, cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("stop")
                            .danger()
                            .icon(IconName::Square)
                            .label("Stop")
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                    ),
            )
            .child(
                div()
                    .id("live-transcript")
                    .flex_1()
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .overflow_y_scroll()
                    .bg(cx.theme().muted)
                    .child(rows),
            )
    }

    fn meetings_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().v_flex().gap_1();
        if self.sessions.is_empty() {
            list = list.child(Label::new("No meetings yet. Start one from the sidebar."));
        }
        for entry in &self.sessions {
            let path = entry.path.clone();
            list = list.child(
                div()
                    .id(format!("row-{}", entry.name))
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .hover(|style| style.bg(cx.theme().muted))
                    .child(Icon::new(IconName::FileText).text_color(cx.theme().muted_foreground))
                    .child(Label::new(title_of(entry)).text_sm())
                    .child(div().flex_1())
                    .child(
                        Label::new(when(&entry.name))
                            .text_xs()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(entry) = this
                            .sessions
                            .iter()
                            .find(|candidate| candidate.path == path)
                            .cloned()
                        {
                            this.open(entry, window, cx);
                        }
                    })),
            );
        }
        div()
            .v_flex()
            .gap_3()
            .p_6()
            .flex_1()
            .min_w_0()
            .child(self.header("Meetings", cx))
            .child(list)
    }

    fn meeting_view(&mut self, path: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let notes = self
            .viewing
            .as_ref()
            .map(|open| open.meeting.notes.len())
            .unwrap_or(0);

        let mut rows = div().v_flex().gap_2();
        if let Some(open) = &self.viewing {
            match self.tab {
                Tab::Transcript => {
                    if open.meeting.lines.is_empty() {
                        rows = rows.child(Label::new("No transcript in this file."));
                    }
                    for line in &open.meeting.lines {
                        rows = rows.child(line_row(line.channel, line.at, &line.text, cx));
                    }
                }
                Tab::Notes => {
                    if open.meeting.notes.is_empty() {
                        rows = rows.child(Label::new("No notes yet."));
                    }
                    for note in &open.meeting.notes {
                        rows = rows.child(
                            div()
                                .h_flex()
                                .gap_2()
                                .items_start()
                                .child(
                                    Label::new(clock(note.at))
                                        .text_xs()
                                        .w(px(44.))
                                        .text_color(cx.theme().muted_foreground),
                                )
                                .child(Label::new(note.text.clone()).text_sm()),
                        );
                    }
                }
                Tab::Summary => match &open.meeting.summary {
                    Some(summary) if !summary.markdown.is_empty() => {
                        for line in summary.markdown.lines() {
                            rows = rows.child(Label::new(line.to_string()).text_sm());
                        }
                    }
                    _ => {
                        rows = rows.child(Label::new(
                            "No summary yet. Summaries arrive in the next step.",
                        ));
                    }
                },
            }
        }

        let mut tabs = div().h_flex().gap_1();
        for (tab, id, label) in [
            (Tab::Transcript, "tab-transcript", "Transcript".to_string()),
            (Tab::Notes, "tab-notes", format!("Notes ({notes})")),
            (Tab::Summary, "tab-summary", "Summary".to_string()),
        ] {
            let active = self.tab == tab;
            let button = if active {
                Button::new(id).primary()
            } else {
                Button::new(id).ghost()
            };
            tabs = tabs.child(
                button.compact().label(label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    },
                )),
            );
        }
        let for_reveal = path.to_path_buf();
        let for_copy = path.to_path_buf();
        let title = self
            .sessions
            .iter()
            .find(|entry| entry.path == path)
            .map(title_of)
            .unwrap_or_else(|| "Meeting".to_string());
        div()
            .v_flex()
            .gap_3()
            .p_6()
            .flex_1()
            .min_w_0()
            .child(self.header(title, cx))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .children(self.title_input.as_ref().map(|input| {
                        div().flex_1().child(Input::new(input))
                    }))
                    .child(
                        Button::new("reveal")
                            .ghost()
                            .compact()
                            .label("Reveal")
                            .on_click(move |_, _, _| {
                                let _ = std::process::Command::new("open")
                                    .arg("-R")
                                    .arg(&for_reveal)
                                    .spawn();
                            }),
                    )
                    .child(
                        Button::new("copy")
                            .ghost()
                            .compact()
                            .label("Copy")
                            .on_click(move |_, _, _| {
                                if let Ok(text) = std::fs::read_to_string(&for_copy) {
                                    if let Ok(mut child) = std::process::Command::new("pbcopy")
                                        .stdin(std::process::Stdio::piped())
                                        .spawn()
                                    {
                                        use std::io::Write;
                                        if let Some(stdin) = child.stdin.as_mut() {
                                            let _ = stdin.write_all(text.as_bytes());
                                        }
                                    }
                                }
                            }),
                    ),
            )
            .child(tabs)
            .child(
                div()
                    .id("saved-transcript")
                    .flex_1()
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .overflow_y_scroll()
                    .bg(cx.theme().muted)
                    .child(rows),
            )
    }

    fn settings_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = session::directory();
        div()
            .v_flex()
            .gap_4()
            .p_6()
            .flex_1()
            .min_w_0()
            .child(self.header("Settings", cx))
            .child(Label::new("Transcription").text_sm())
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.endpoint)))
                    .child(
                        Button::new("reveal-settings")
                            .ghost()
                            .compact()
                            .label("Reveal folder")
                            .on_click(move |_, _, _| {
                                let _ = std::process::Command::new("open")
                                    .arg(&folder)
                                    .spawn();
                            }),
                    ),
            )
            .child(
                Label::new("Audio is sent to an OpenAI-compatible endpoint.")
                    .text_xs(),
            )
    }
}

fn line_row(channel: usize, at: f64, text: &str, cx: &mut Context<Meetlog>) -> impl IntoElement {
    let who = if channel == 0 { "You" } else { "Them" };
    div()
        .h_flex()
        .gap_2()
        .items_start()
        .child(
            Label::new(clock(at))
                .text_xs()
                .w(px(44.))
                .text_color(cx.theme().muted_foreground),
        )
        .child(
            Label::new(who)
                .text_xs()
                .w(px(40.))
                .text_color(cx.theme().muted_foreground),
        )
        .child(Label::new(text.to_string()).text_sm())
}

fn pump(lines: Receiver<Line>, cx: &mut Context<Meetlog>) {
    cx.spawn(|this: WeakEntity<Meetlog>, cx: &mut AsyncApp| {
        let mut cx = cx.clone();
        async move {
            loop {
                match lines.recv_timeout(Duration::from_millis(150)) {
                    Ok(line) => {
                        let updated = this.update(&mut cx, |this, cx| {
                            if let Some(session) = this.session.as_mut() {
                                if let Err(err) = session.append(line.channel, line.at, &line.text) {
                                    eprintln!("session: {err:#}");
                                }
                            }
                            this.lines.push(line);
                            cx.notify();
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
        }
    })
    .detach();
}

impl Render for Meetlog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.sidebar(window, cx);
        let route = self.route.clone();
        let body = if self.live && self.handle.is_some() {
            self.live_view(cx).into_any_element()
        } else {
            match route {
                Route::Meetings => self.meetings_view(cx).into_any_element(),
                Route::Meeting(path) => self.meeting_view(&path, cx).into_any_element(),
                Route::Settings => self.settings_view(cx).into_any_element(),
            }
        };

        div()
            .v_flex()
            .size_full()
            .child(TitleBar::new())
            .child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(body),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                window_min_size: Some(size(px(820.), px(560.))),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| Meetlog::new(window, cx));
                if std::env::var("MEETLOG_AUTOSTART").is_ok() {
                    view.update(cx, |this, cx| this.autostart(cx));
                }
                view
            })
            .detach_and_log_err(cx);
        });
}
