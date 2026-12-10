extern crate gpui_kit as gpui;

use gpui_kit::component::button::*;
use gpui_kit::component::label::Label;
use gpui_kit::component::*;
use gpui_kit::*;

#[derive(Clone, Copy)]
enum Source {
    Mic,
    System,
    Meeting,
}

struct Meetlog {
    status: String,
    transcript: String,
    busy: bool,
}

impl Meetlog {
    fn new() -> Self {
        Self {
            status: "Ready. Start the bridge, then record.".to_string(),
            transcript: String::new(),
            busy: false,
        }
    }

    fn record(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = match source {
            Source::Mic => "Recording 10 s from the default input…",
            Source::System => "Recording 10 s of system audio…",
            Source::Meeting => "Recording both sides for 10 s…",
        }
        .to_string();
        self.transcript.clear();
        cx.notify();

        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let base = meetlog::bridge::DEFAULT_BASE;
                        if let Source::Meeting = source {
                            let sides = meetlog::meeting::record(10.0)?;
                            let wav = meetlog::audio::stereo_wav(&sides.mine, &sides.theirs)?;
                            let channels = meetlog::bridge::listen_channels(&wav, base)?;
                            let mut text = String::new();
                            for (index, line) in channels.iter().enumerate() {
                                if line.trim().is_empty() {
                                    continue;
                                }
                                let who = if index == 0 { "You" } else { "Them" };
                                text.push_str(who);
                                text.push_str(": ");
                                text.push_str(line.trim());
                                text.push('\n');
                            }
                            return Ok(text.trim_end().to_string());
                        }
                        let recording = match source {
                            Source::Mic => meetlog::audio::record(10.0)?,
                            Source::System => {
                                let capture = meetlog::system::record(10.0)?;
                                meetlog::audio::Recording {
                                    samples: capture.samples,
                                    rate: capture.rate,
                                }
                            }
                            Source::Meeting => unreachable!(),
                        };
                        let wav = meetlog::audio::wav_16k(&recording)?;
                        meetlog::bridge::transcribe(&wav, base)
                    })
                    .await;

                this.update(&mut cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(text) => {
                            this.status = "Transcribed".to_string();
                            this.transcript = text.clone();
                            meetlog::store::save_last(&text).ok();
                        }
                        Err(err) => this.status = format!("Failed: {err:#}"),
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

impl Render for Meetlog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.busy {
            "Recording…"
        } else {
            "Record 10 s"
        };
        div()
            .v_flex()
            .gap_3()
            .p_6()
            .size_full()
            .child(Label::new("Meetlog").text_xl())
            .child(Label::new(self.status.clone()).text_sm())
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("record")
                            .primary()
                            .label(label)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.record(Source::Mic, cx))),
                    )
                    .child(
                        Button::new("record-system")
                            .label("Record system 10 s")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.record(Source::System, cx)
                            })),
                    )
                    .child(
                        Button::new("record-meeting")
                            .label("Record meeting 10 s")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.record(Source::Meeting, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .child(Label::new(if self.transcript.is_empty() {
                        "The transcript will appear here.".to_string()
                    } else {
                        self.transcript.clone()
                    })),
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
