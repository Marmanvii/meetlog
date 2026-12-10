extern crate gpui_kit as gpui;

use gpui_kit::component::button::*;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::*;
use meetlog::config::Config;
use meetlog::preflight;
use meetlog::session::{self, Session};
use meetlog::stream::{self, Handle, Line};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::path::PathBuf;
use std::time::Duration;

struct Open {
    path: PathBuf,
    lines: Vec<String>,
}

struct Meetlog {
    config: Config,
    endpoint: Entity<InputState>,
    subscriptions: Vec<Subscription>,
    status: String,
    lines: Vec<Line>,
    handle: Option<Handle>,
    session: Option<Session>,
    sessions: Vec<session::Entry>,
    viewing: Option<Open>,
    title_input: Option<Entity<InputState>>,
    query: Entity<InputState>,
    settings: Option<&'static str>,
    level: f32,
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

impl Meetlog {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = Config::load();
        let endpoint = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(config.base_url.clone())
                .placeholder("http://127.0.0.1:8477/v1")
        });
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search")
        });
        let search_subscription = cx.subscribe_in(&query, window, {
            let query = query.clone();
            move |this, _, event: &InputEvent, _window, cx| {
                if let InputEvent::Change = event {
                    let text = query.read(cx).value().to_string();
                    this.sessions = session::search(&text);
                    cx.notify();
                }
            }
        });
        let subscriptions = vec![search_subscription, cx.subscribe_in(&endpoint, window, {
            let endpoint = endpoint.clone();
            move |this, _, event: &InputEvent, _window, cx| {
                if let InputEvent::Change = event {
                    this.config.base_url = endpoint.read(cx).value().to_string();
                    this.config.save();
                }
            }
        })];
        Self {
            config,
            endpoint,
            subscriptions,
            status: "Stopped".to_string(),
            lines: Vec::new(),
            handle: None,
            session: None,
            sessions: session::list(),
            viewing: None,
            title_input: None,
            query,
            settings: None,
            level: 0.0,
        }
    }

    fn open(&mut self, entry: session::Entry, window: &mut Window, cx: &mut Context<Self>) {
        let title = if entry.title.is_empty() {
            entry.name.clone()
        } else {
            entry.title.clone()
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let path = entry.path.clone();
        let subscription = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _window, cx| {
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
            lines: session::read_lines(&entry.path),
        });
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

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.handle.is_some() {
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
        self.viewing = None;
        self.title_input = None;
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
        cx.notify();
        pump(lines, cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.handle.take() {
            handle.stop();
        }
        self.session = None;
        self.sessions = session::list();
        self.status = "Stopped".to_string();
        cx.notify();
    }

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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listening = self.handle.is_some();

        let mut sidebar = div()
            .id("sessions")
            .w(px(208.))
            .h_full()
            .v_flex()
            .gap_1()
            .p_3()
            .overflow_y_scroll()
            .child(Label::new("Sessions").text_xs())
            .child(div().child(Input::new(&self.query)).mb_2())
            .child(
                Button::new("live")
                    .ghost()
                    .compact()
                    .label("Live transcript")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.viewing = None;
                        this.title_input = None;
                        cx.notify();
                    })),
            );
        for (index, entry) in self.sessions.iter().enumerate() {
            let name = entry.name.clone();
            sidebar = sidebar.child(
                Button::new(format!("session-{index}"))
                    .ghost()
                    .compact()
                    .label(if entry.title.is_empty() {
                        entry.name.clone()
                    } else {
                        entry.title.clone()
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let entry = this.sessions[index].clone();
                        this.open(entry, window, cx);
                    })),
            );
        }

        let mut transcript = div().v_flex().gap_2().size_full();
        if let Some(open) = &self.viewing {
            let for_reveal = open.path.clone();
            let for_copy = open.path.clone();
            transcript = transcript.child(
                div()
                    .h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .children(self.title_input.as_ref().map(Input::new)),
                    )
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
            );
            for line in &open.lines {
                transcript = transcript.child(Label::new(line.clone()).text_sm());
            }
        } else {
            if self.lines.is_empty() {
                transcript = transcript.child(Label::new(if listening {
                    "Waiting for speech."
                } else {
                    "Start listening to collect a transcript."
                }));
            }
            for line in &self.lines {
                let who = if line.channel == 0 { "You" } else { "Them" };
                transcript = transcript.child(
                    div()
                        .h_flex()
                        .gap_2()
                        .items_start()
                        .child(Label::new(who).text_xs().w_12())
                        .child(Label::new(clock(line.at)).text_xs().w_12())
                        .child(Label::new(line.text.clone()).text_sm()),
                );
            }
        }

        div()
            .h_flex()
            .size_full()
            .child(sidebar)
            .child(
                div()
                    .v_flex()
                    .gap_3()
                    .p_6()
                    .flex_1()
                    .h_full()
                    .child(Label::new("Meetlog").text_xl())
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .items_center()
                            .child(Label::new("Endpoint").text_xs())
                            .child(div().flex_1().child(Input::new(&self.endpoint))),
                    )
                    .child(
                div()
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .child(if listening {
                        Button::new("stop")
                            .primary()
                            .label("Stop")
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                    } else {
                        Button::new("start")
                            .primary()
                            .label("Start listening")
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                    })
                    .child(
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
                                    .w(px(64. * self.level.clamp(0.0, 1.0))),
                            ),
                    )
                    .child(Label::new(self.status.clone()).text_sm())
                    .children(self.settings.map(|url| {
                        Button::new("fix")
                            .label("Open Settings")
                            .on_click(move |_, _, _| {
                                let _ = std::process::Command::new("open").arg(url).spawn();
                            })
                    })),
            )
                    .child(
                        div()
                            .id("transcript")
                            .flex_1()
                            .w_full()
                            .p_3()
                            .rounded_md()
                            .overflow_y_scroll()
                            .bg(cx.theme().muted)
                            .child(transcript),
                    ),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let view = cx.new(|cx| Meetlog::new(window, cx));
                if std::env::var("MEETLOG_AUTOSTART").is_ok() {
                    view.update(cx, |this, cx| this.autostart(cx));
                }
                view
            })
            .detach_and_log_err(cx);
        });
}
