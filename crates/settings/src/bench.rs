//! The test that finds the best configuration. It runs in a program of its own
//! and this shows what it says.

use std::{
    io::{self, BufReader, ErrorKind},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, TryRecvError, channel},
};

use eframe::egui::{Align2, Context, CornerRadius, Rect, Sense, Ui, WidgetInfo, pos2, vec2};
use latch_bench::{Change, Event, Report, Speed, Step, Trial, advise, changes};
use latch_core::{
    config::{BufferMode, Codec, Config, EncoderPath},
    ipc::{self, State},
};

use crate::{
    app::App,
    motion::{QUICK, follow},
    pages::{clock, size},
    theme::{ACCENT, BAD, BRIGHT, DIM, TEXT, WARN, WELL, strong, text},
    widgets::{HEIGHT, Kind, button, fold, half, headline, line, note},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Bench {
    /// Missing if it could not be started.
    child: Option<Child>,
    events: Receiver<Event>,
    progress: f32,
    step: Step,
    result: Option<Result<Box<Report>, String>>,
}

impl Bench {
    pub fn start(ctx: &Context, config: &Config, state: &State) -> Self {
        let mut config = shown(config);
        if config.save.dir.as_os_str().is_empty() {
            config.save.dir = state.clip_folder.clone().into();
        }
        let (sender, events) = channel();
        let started = spawn(&config).map(|mut child| {
            let output = child.stdout.take();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let Some(mut output) = output.map(BufReader::new) else { return };
                while let Ok(event) = ipc::receive(&mut output) {
                    if sender.send(event).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
                // Lets the window find out that nothing more will come.
                drop(sender);
                ctx.request_repaint();
            });
            child
        });
        let (child, failed) = match started {
            Ok(child) => (Some(child), None),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                (None, Some(Err("Falta o latch-bench.exe. Instale o Latch de novo.".into())))
            }
            Err(e) => (None, Some(Err(format!("O teste não abriu: {e}")))),
        };
        Self { child, events, progress: 0.0, step: Step::Prepare, result: failed }
    }

    fn receive(&mut self) {
        while self.result.is_none() {
            match self.events.try_recv() {
                Ok(Event::Progress(share, step)) => (self.progress, self.step) = (share, step),
                Ok(Event::Done(report)) => self.result = Some(Ok(report)),
                Ok(Event::Failed(e)) => self.result = Some(Err(e)),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    let words = "O teste parou no meio. O driver de vídeo pode ter falhado.";
                    self.result = Some(Err(words.into()));
                }
            }
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The draft as the video page shows it. A wish that the codec cannot fulfil
/// stays in the draft, but the page shows it as off.
fn shown(draft: &Config) -> Config {
    let mut config = draft.clone();
    let video = &mut config.video;
    video.ten_bit &= video.allows_ten_bit();
    video.full_colour &= video.allows_full_colour();
    config
}

fn spawn(config: &Config) -> io::Result<Child> {
    let config = toml::to_string(config).map_err(io::Error::other)?;
    let mut child = Command::new(std::env::current_exe()?.with_file_name("latch-bench.exe"))
        .arg("--pipe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        ipc::send(&mut input, &config)?;
    }
    Ok(child)
}

fn codec(codec: Codec) -> &'static str {
    match codec {
        Codec::Av1 => "AV1",
        Codec::Hevc => "HEVC",
        Codec::H264 => "H.264",
    }
}

fn through(path: EncoderPath) -> &'static str {
    match path {
        EncoderPath::Auto => "",
        EncoderPath::Windows => " pelo Windows",
    }
}

fn place(mode: BufferMode) -> &'static str {
    match mode {
        BufferMode::Ram => "Memória",
        BufferMode::Hybrid => "Misto",
        BufferMode::Disk => "SSD",
    }
}

pub fn show(app: &mut App, ui: &mut Ui, state: &State) {
    let Some(mut bench) = app.bench.take() else { return };
    bench.receive();
    let stay = match &bench.result {
        None => running(ui, &bench),
        Some(Err(e)) => {
            headline(ui, &[("O teste ", false), ("não terminou", true)]);
            ui.add_space(8.0);
            note(ui, BAD, e);
            buttons(app, ui, state, None)
        }
        Some(Ok(report)) => finished(app, ui, state, report),
    };
    // A new test may have taken its place.
    if stay && app.bench.is_none() {
        app.bench = Some(bench);
    }
}

fn running(ui: &mut Ui, bench: &Bench) -> bool {
    let (lead, what) = match bench.step {
        Step::Prepare => ("Preparando ", "o teste".to_string()),
        Step::Encoder(c, path) => ("Testando ", format!("{}{}", codec(c), through(path))),
        Step::Disk => ("Testando ", "o disco".into()),
    };
    headline(ui, &[(lead, false), (&what, true)]);
    ui.add_space(20.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    let share = bench.progress;
    response.widget_info(|| {
        let role = eframe::egui::Role::ProgressIndicator;
        WidgetInfo::labeled(role, true, format!("{:.0}%", share * 100.0))
    });
    ui.painter().rect_filled(rect, CornerRadius::same(2), WELL);
    // It moves in short steps: a window that draws all the time would be part
    // of what is measured.
    let share = follow(ui.ctx(), response.id, share, QUICK);
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * share, rect.height()));
    ui.painter().rect_filled(done, CornerRadius::same(2), ACCENT);
    ui.add_space(12.0);
    note(ui, DIM, "Leva cerca de meio minuto. Para um resultado melhor, feche os jogos.");
    note(ui, DIM, "O replay continua gravando.");
    ui.add_space(24.0);
    let mut stay = true;
    ui.horizontal(|ui| {
        ui.set_min_height(HEIGHT);
        stay = !button(ui, Kind::Normal, "Cancelar").clicked();
    });
    stay
}

fn finished(app: &mut App, ui: &mut Ui, state: &State, report: &Report) -> bool {
    let Some(new) = advise(report, &shown(&app.draft)) else {
        let works = report.trials.iter().any(|t| t.result.is_ok());
        let end = if works { "deu conta nesta placa" } else { "funcionou nesta placa" };
        headline(ui, &[("Nenhum codec ", false), (end, true)]);
        ui.add_space(20.0);
        table(ui, &report.trials, None);
        return buttons(app, ui, state, None);
    };
    let differs = changes(&app.draft, &new);
    if differs.is_empty() {
        headline(ui, &[("Este PC já usa ", false), ("a melhor configuração", true)]);
    } else {
        let best = format!("{} a {} fps", codec(new.video.codec), new.capture.fps);
        headline(ui, &[("O melhor para este PC é ", false), (&best, true)]);
    }
    ui.add_space(20.0);

    for change in &differs {
        let (title, value, before) = words(*change, &app.draft, &new);
        row(ui, title, |ui, at| {
            let value = ui.painter().text(at, Align2::LEFT_CENTER, value, strong(17.0), TEXT);
            let at = pos2(value.right() + 14.0, at.y);
            let before = format!("antes {before}");
            ui.painter().text(at, Align2::LEFT_CENTER, before, text(14.0), DIM);
        });
    }
    if !differs.is_empty() {
        ui.add_space(24.0);
    }

    let best = (new.video.codec, new.video.encoder);
    // The direct path of every codec, and the recommended one. The others are
    // in the advanced section.
    let own = |t: &&Trial| t.path == EncoderPath::Auto || (t.codec, t.path) == best;
    let main: Vec<_> = report.trials.iter().filter(own).cloned().collect();
    table(ui, &main, Some(best));
    let restarts = state.config.restarts_recording(&new);
    let kept = state.status.buffered_seconds.min(state.config.buffer.seconds);
    let warning = (!differs.is_empty() && restarts && kept > 0)
        .then(|| format!("Aplicar reinicia a gravação e apaga os {} guardados.", clock(kept)));
    ui.add_space(20.0);
    if let Some(warning) = &warning {
        note(ui, WARN, warning);
    }
    let stay = buttons(app, ui, state, (!differs.is_empty()).then_some(&new));
    ui.add_space(24.0);
    fold(ui, "Outros caminhos até a placa e velocidade do disco", |ui| {
        let others: Vec<_> = report.trials.iter().filter(|t| !own(t)).cloned().collect();
        if !others.is_empty() {
            table(ui, &others, None);
        }
        row(ui, "Processador por quadro", |ui, at| {
            let used = report.trials.iter().find(|t| (t.codec, t.path) == best);
            let words = used.and_then(|t| t.result.as_ref().ok()).map_or("".into(), |s| {
                format!("{:.1} ms, com {}", s.cpu_us / 1000.0, codec(best.0)).replace('.', ",")
            });
            ui.painter().text(at, Align2::LEFT_CENTER, words, text(17.0), TEXT);
        });
        row(ui, "Disco do replay", |ui, at| {
            let words = report.disk.map_or("Não foi possível escrever na pasta".into(), |d| {
                format!("Grava {:.0} MB/s, espaço para {}", d.write, size(d.free_mb as f64))
            });
            ui.painter().text(at, Align2::LEFT_CENTER, words, text(17.0), TEXT);
        });
    });
    stay
}

/// The buttons below a result. Returns whether it stays on screen.
fn buttons(app: &mut App, ui: &mut Ui, state: &State, new: Option<&Config>) -> bool {
    ui.add_space(12.0);
    let mut stay = true;
    ui.horizontal(|ui| {
        ui.set_min_height(HEIGHT);
        ui.spacing_mut().item_spacing.x = 12.0;
        if let Some(new) = new {
            ui.add_enabled_ui(!app.applying(), |ui| {
                if button(ui, Kind::Primary, "Aplicar").clicked() {
                    app.apply(new.clone());
                }
            });
        }
        if button(ui, Kind::Normal, "Testar de novo").clicked() {
            app.bench = Some(Bench::start(ui.ctx(), &app.draft, state));
        }
        stay = !button(ui, Kind::Normal, "Voltar").clicked();
    });
    stay
}

/// A line of a result: a name on the left, the rest drawn from the middle on.
fn row(ui: &mut Ui, title: &str, rest: impl FnOnce(&mut Ui, eframe::egui::Pos2)) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 49.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(eframe::egui::Role::Label, true, title));
    line(ui, rect.top());
    let middle = rect.top() + 25.0;
    let at = pos2(rect.left(), middle);
    ui.painter().text(at, Align2::LEFT_CENTER, title, text(17.0), TEXT);
    let left = half(ui);
    rest(ui, pos2(rect.left() + left, middle));
}

/// How much slower a game gets. The test repeats it within 0.2 percentage
/// points.
fn loss(speed: &Speed) -> String {
    match speed.game.map(|loss| (loss * 1000.0).round() as u32) {
        None => "não medida".into(),
        Some(0) => "menos de 0,1%".into(),
        Some(tenths) => format!("{},{}%", tenths / 10, tenths % 10),
    }
}

fn table(ui: &mut Ui, trials: &[Trial], best: Option<(Codec, EncoderPath)>) {
    // Where the last column starts, seen from the middle.
    let last = half(ui) / 2.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let left = rect.left() + half(ui);
    for (x, words) in [(left, "Perda no jogo"), (left + last, "Velocidade máxima")] {
        ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, words, text(14.0), DIM);
    }
    for trial in trials {
        let name = format!("{}{}", codec(trial.codec), through(trial.path));
        let chosen = best == Some((trial.codec, trial.path));
        row(ui, &name, |ui, at| {
            if chosen {
                let at = pos2(at.x - 24.0, at.y);
                let font = strong(14.0);
                ui.painter().text(at, Align2::RIGHT_CENTER, "Recomendado", font, BRIGHT);
            }
            let write = |at, words: String, color| {
                ui.painter().text(at, Align2::LEFT_CENTER, words, text(17.0), color);
            };
            match &trial.result {
                Ok(speed) => {
                    write(at, loss(speed), TEXT);
                    let at = pos2(at.x + last, at.y);
                    write(at, format!("{:.0} fps", speed.fps), TEXT);
                }
                Err(_) => write(at, "Não existe nesta placa".into(), DIM),
            }
        });
    }
}

/// The name of a setting, its new value and the old one.
fn words(change: Change, from: &Config, to: &Config) -> (&'static str, String, String) {
    let both = |title, value: &dyn Fn(&Config) -> String| (title, value(to), value(from));
    match change {
        Change::Codec => both("Codec", &|c| codec(c.video.codec).into()),
        Change::Encoder => both("Acesso à placa", &|c| match c.video.encoder {
            EncoderPath::Auto => "Direto".into(),
            EncoderPath::Windows => "Windows".into(),
        }),
        Change::Fps => both("Quadros por segundo", &|c| c.capture.fps.to_string()),
        Change::Mode => both("Onde guardar", &|c| place(c.buffer.mode).into()),
        Change::Memory => both("Memória máxima", &|c| size(c.buffer.ram_mb as f64)),
        Change::KeepFree => {
            both("Memória livre para jogos", &|c| size(c.buffer.keep_free_mb as f64))
        }
        Change::Limit => both("Tamanho máximo do replay", &|c| size(c.buffer.max_mb as f64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wishes_that_the_window_shows_are_tested() {
        let mut config = Config::default();
        (config.video.ten_bit, config.video.full_colour) = (true, true);
        let mut wishes = |codec, encoder| {
            (config.video.codec, config.video.encoder) = (codec, encoder);
            let video = shown(&config).video;
            (video.ten_bit, video.full_colour)
        };
        assert_eq!(wishes(Codec::Hevc, EncoderPath::Auto), (true, true));
        assert_eq!(wishes(Codec::Hevc, EncoderPath::Windows), (true, false));
        assert_eq!(wishes(Codec::Av1, EncoderPath::Auto), (true, false));
        assert_eq!(wishes(Codec::H264, EncoderPath::Auto), (false, false));
    }
}
