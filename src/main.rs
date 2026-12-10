extern crate gpui_kit as gpui;

use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::*;
use meetlog::stream::{self, Handle, Line};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

struct Meetlog {
    status: String,
    lines: Vec<Line>,
    handle: Option<Handle>,
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

impl Meetlog {
    fn new() -> Self {
        Self {
            status: "Stopped".to_string(),
            lines: Vec::new(),
            handle: None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.handle.is_some() {
            return;
        }
        let (handle, lines) = match stream::start() {
            Ok(pair) => pair,
            Err(err) => {
                self.status = format!("Could not start: {err:#}");
                cx.notify();
                return;
            }
        };
        self.handle = Some(handle);
        self.status = "Listening".to_string();
        self.lines.clear();
        cx.notify();
        self.pump(lines, cx);
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.handle.take() {
            handle.stop();
        }
        self.status = "Stopped".to_string();
        cx.notify();
    }

    fn pump(&mut self, lines: Receiver<Line>, cx: &mut Context<Self>) {
        cx.spawn(|this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                loop {
                    match lines.recv_timeout(Duration::from_millis(150)) {
                        Ok(line) => {
                            let updated = this.update(&mut cx, |this, cx| {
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
}

impl Render for Meetlog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listening = self.handle.is_some();

        let mut transcript = div().v_flex().gap_2().size_full();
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

        div()
            .v_flex()
            .gap_3()
            .p_6()
            .size_full()
            .child(Label::new("Meetlog").text_xl())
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
                    .child(Label::new(self.status.clone()).text_sm()),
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
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Meetlog::new())
            })
            .detach_and_log_err(cx);
        });
}
