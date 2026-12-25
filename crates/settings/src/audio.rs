//! The page with the tracks. A track is one line until it is opened.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};
use latch_core::{
    config::{Config, Source, Track},
    ipc::State,
};

use crate::{
    app::App,
    motion::{CALM, QUICK, follow_bool},
    pages::waits,
    theme::{self, BAND, BRIGHT, DIM, RADIUS, TEXT, WARN, text},
    widgets::{
        HEIGHT, Kind, Look, Moved, Row, Slider, beside, button, button_width, chevron, detail, fit,
        fold, half, headline, input, line, link, list, meter, note, segments, slider, switch,
        typed, unroll, waiting_dot,
    },
};

/// Where the name of a track starts, after its switch.
const INDENT: f32 = 64.0;
const MOST: usize = 8;

pub fn show(app: &mut App, ui: &mut Ui, state: &State) {
    let tracks = &app.draft.audio.tracks;
    let count = tracks.iter().filter(|t| t.enabled).count();
    let top = match count {
        0 => headline(ui, &[("Gravar ", false), ("sem áudio", true)]),
        1 => headline(ui, &[("Gravar ", false), ("1 faixa", true), (" de áudio", false)]),
        n => headline(
            ui,
            &[("Gravar ", false), (&format!("{n} faixas"), true), (" de áudio", false)],
        ),
    };
    let left = top.right() - button_width(ui, "Adicionar faixa");
    let area = Rect::from_min_size(pos2(left, top.top() + 4.0), vec2(top.right() - left, HEIGHT));
    let full = tracks.len() >= MOST;
    beside(ui, area, |ui| {
        ui.add_enabled_ui(!full, |ui| {
            if button(ui, Kind::Normal, "Adicionar faixa").clicked() {
                app.draft.audio.tracks.push(Track {
                    name: "Nova faixa".into(),
                    source: Source::App { app: String::new() },
                    enabled: true,
                    gain: 1.0,
                });
                app.track = Some(app.draft.audio.tracks.len() - 1);
            }
        });
    });
    ui.add_space(8.0);
    let tracks = &mut app.draft.audio.tracks;
    if let Some((desktop, name)) = twice(tracks) {
        let words = format!("{} já tem faixa própria e também entra no som do PC.", program(&name));
        let rect = note(ui, WARN, &words);
        let at = pos2(rect.right() + 12.0, rect.center().y);
        if link(ui, at, 14.0, "Tirar do som do PC").clicked() {
            tracks[desktop].source = Source::Desktop { except: name };
        }
    } else if tracks.first().is_some_and(|t| t.source == Source::Mix && t.enabled) {
        note(
            ui,
            DIM,
            "A maioria dos players toca só a primeira, por isso ela junta todas as outras.",
        );
    } else {
        note(ui, DIM, "A maioria dos players toca só a primeira. As outras servem para editar.");
    }
    ui.add_space(20.0);

    // If the number of tracks differs, they cannot be matched to the recording.
    let same = state.config.audio.tracks.len() == app.draft.audio.tracks.len();
    let mut remove = None;
    for i in 0..app.draft.audio.tracks.len() {
        let peak = state.status.levels.get(i).copied().filter(|_| same).unwrap_or(0.0);
        let changed = !same && i >= state.config.audio.tracks.len()
            || same && {
                let mut one = (*state.config).clone();
                one.audio.tracks[i] = app.draft.audio.tracks[i].clone();
                state.config.restarts_recording(&one)
            };
        if track(app, ui, i, peak, changed, state) {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        app.draft.audio.tracks.remove(i);
        app.track = None;
    }
    let rate = |to: &mut Config, from: &Config| to.audio.bitrate_kbps = from.audio.bitrate_kbps;
    let rate_waits = waits(&state.config, &app.draft, rate);
    fold(ui, "Qualidade do som", |ui| {
        let row = Row::new("Qualidade do som", "Em kbps, para cada faixa.").waits(rate_waits);
        row.show(ui, |ui| {
            let options = [(96, "96"), (128, "128"), (160, "160"), (192, "192")];
            segments(ui, &mut app.draft.audio.bitrate_kbps, &options, |_| true);
        });
    });
}

/// The desktop track that contains a program with a track of its own, which
/// would then be heard twice.
fn twice(tracks: &[Track]) -> Option<(usize, String)> {
    tracks.iter().enumerate().filter(|(_, t)| t.enabled).find_map(|(i, desktop)| {
        let Source::Desktop { except } = &desktop.source else { return None };
        tracks.iter().filter(|t| t.enabled).find_map(|t| match &t.source {
            Source::App { app } if !app.is_empty() && !app.eq_ignore_ascii_case(except) => {
                Some((i, app.clone()))
            }
            _ => None,
        })
    })
}

/// The name of an executable as people say it.
fn program(exe: &str) -> &str {
    exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe)
}

fn microphone(id: &str, state: &State) -> String {
    let found = state.microphones.iter().find(|d| d.id == id);
    found.map_or("Microfone desconectado".into(), |d| d.name.clone())
}

/// What a track records, in words.
fn describe(source: &Source, state: &State) -> String {
    match source {
        Source::Mix => "Todas as faixas juntas".into(),
        Source::Microphone { device } if device.is_empty() => "Microfone padrão do Windows".into(),
        Source::Microphone { device } => microphone(device, state),
        Source::App { app } if app.is_empty() => "Escolha um aplicativo".into(),
        Source::App { app } => format!("Aplicativo {}", program(app)),
        Source::Desktop { except } if except.is_empty() => "Tudo o que o PC toca".into(),
        Source::Desktop { except } => format!("Tudo o que o PC toca, menos {}", program(except)),
    }
}

/// Returns whether the track shall be removed.
fn track(
    app: &mut App,
    ui: &mut Ui,
    index: usize,
    peak: f32,
    changed: bool,
    state: &State,
) -> bool {
    let open = app.track == Some(index);
    let id = Id::unique("track").with(index);
    let track = &mut app.draft.audio.tracks[index];
    let turn = follow_bool(ui.ctx(), id.with("open"), open, CALM);
    let band = ui.painter().add(Shape::Noop);
    let half = half(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 73.0), Sense::hover());
    // A line separates the tracks. An open one has a background instead.
    if app.track != Some(index) && (index == 0 || app.track != Some(index - 1)) {
        line(ui, rect.top());
    }
    let (upper, lower) = (rect.top() + 27.0, rect.top() + 49.0);
    let left = Rect::from_min_size(rect.min, vec2(INDENT, rect.height()));
    switch(ui, id.with("switch"), left, &mut track.enabled, &format!("Gravar {}", track.name));
    if changed {
        waiting_dot(ui, pos2(rect.left() - 12.0, rect.center().y));
    }

    let words = Rect::from_min_max(
        pos2(rect.left() + INDENT, rect.top()),
        pos2(rect.left() + half - 16.0, rect.bottom()),
    );
    let corner = Rect::from_min_max(pos2(rect.right() - 48.0, rect.top()), rect.max);
    let name_part = ui.interact(words, id.with("name"), Sense::click());
    let arrow = ui.interact(corner, id.with("arrow"), Sense::click());
    arrow.widget_info(|| {
        let label = format!("Editar {}", track.name);
        WidgetInfo::selected(egui::Role::DisclosureTriangle, true, open, label)
    });
    let near = arrow.hovered() || name_part.hovered();
    let near = follow_bool(ui.ctx(), id.with("hover"), near, QUICK);
    let strength = follow_bool(ui.ctx(), id.with("on"), track.enabled, QUICK);
    let painter = ui.painter().with_clip_rect(words.intersect(ui.clip_rect()));
    let color = DIM.lerp_to_gamma(TEXT, strength);
    let at = pos2(words.left(), upper);
    let name = fit(ui, &track.name, text(17.0), color, words.width());
    painter.galley(at - vec2(0.0, name.size().y / 2.0), name, color);
    let source = describe(&track.source, state);
    let source = fit(ui, &source, text(14.0), DIM, words.width());
    painter.galley(pos2(words.left(), lower - source.size().y / 2.0), source, DIM);
    let center = pos2(rect.right() - 6.0, rect.center().y);
    chevron(ui, center, turn, DIM.lerp_to_gamma(TEXT, near));
    if arrow.has_focus() {
        let ring = Stroke::new(2.0, BRIGHT);
        let around = Rect::from_center_size(center, vec2(28.0, 28.0));
        ui.painter().rect_stroke(around, CornerRadius::same(6), ring, StrokeKind::Outside);
    }
    if arrow.clicked() || name_part.clicked() {
        app.track = if open { None } else { Some(index) };
    }
    for part in [arrow, name_part] {
        part.on_hover_cursor(CursorIcon::PointingHand);
    }

    let width = half - 120.0;
    let place = Rect::from_min_size(pos2(rect.left() + half, upper - 20.0), vec2(width, 40.0));
    beside(ui, place, |ui| {
        ui.add_enabled_ui(track.enabled, |ui| volume(ui, track, place, id));
    });
    let gauge = Rect::from_min_size(pos2(place.left(), lower - 1.5), vec2(width, 3.0));
    meter(ui, id, gauge, if track.enabled { peak } else { 0.0 });

    let mut remove = false;
    unroll(ui, id.with("details"), turn, open, rect.top(), |ui| {
        theme::on_band(ui);
        ui.push_id(id, |ui| {
            remove = details(ui, &mut app.draft.audio.tracks[index], state);
        });
    });
    if turn > 0.0 {
        let all = rect.with_max_y(ui.cursor().top()).expand2(vec2(20.0, 0.0));
        let color = Color32::TRANSPARENT.lerp_to_gamma(BAND, turn);
        ui.painter().set(band, Shape::rect_filled(all, RADIUS, color));
    }
    remove
}

/// The slider goes from 0 to 200 %, with the original volume in the middle. Up
/// to 400 % can be typed.
fn volume(ui: &mut Ui, track: &mut Track, place: Rect, id: Id) {
    let percent = (track.gain * 100.0).round();
    let moved = slider(
        ui,
        Slider {
            label: "Volume",
            value: percent as f64,
            place: (percent / 200.0).min(1.0),
            width: place.width(),
            handle: vec2(10.0, 24.0),
            ticks: &[0.5],
        },
    );
    let mut new = match moved {
        Some(Moved::To(to)) if (to - 0.5).abs() < 0.02 => Some(100.0),
        Some(Moved::To(to)) => Some((to * 200.0).round()),
        Some(Moved::Step(up)) => Some((percent + if up { 5.0 } else { -5.0 }).clamp(0.0, 200.0)),
        None => None,
    };
    let field =
        Rect::from_min_size(pos2(place.right() + 8.0, place.center().y - 17.0), vec2(68.0, 34.0));
    let shown = format!("{percent:.0} %");
    if let Some(words) = typed(ui, id.with("percent"), field, Look::Plain, &shown, "Volume") {
        let number = words.replace('%', "").trim().parse::<f32>().ok();
        new = number.map(|n| n.clamp(0.0, 400.0)).or(new);
    }
    if let Some(new) = new {
        track.gain = new / 100.0;
    }
}

fn details(ui: &mut Ui, track: &mut Track, state: &State) -> bool {
    let mut remove = false;
    ui.add_space(4.0);
    detail(ui, INDENT, "Nome", |ui| {
        let width = ui.available_width() - 12.0 - button_width(ui, "Remover faixa");
        ui.allocate_ui(vec2(width, HEIGHT), |ui| input(ui, &mut track.name, "Nome da faixa"));
        ui.add_space(12.0);
        remove = button(ui, Kind::Normal, "Remover faixa").clicked();
    });
    detail(ui, INDENT, "Origem", |ui| {
        let whole = ui.available_width();
        let mixed = track.source == Source::Mix;
        let first = if mixed { whole } else { (whole * 0.43).round() };
        ui.allocate_ui(vec2(first, HEIGHT), |ui| kind(ui, &mut track.source));
        if mixed {
            return;
        }
        ui.add_space(12.0);
        match &mut track.source {
            Source::Mix => {}
            Source::Microphone { device } => {
                let mut items = vec![("Padrão do Windows".to_string(), device.is_empty())];
                items.extend(state.microphones.iter().map(|d| (d.name.clone(), d.id == *device)));
                let shown = if device.is_empty() {
                    "Padrão do Windows".into()
                } else {
                    microphone(device, state)
                };
                match list(ui, "Microfone", &shown, &items) {
                    Some(0) => device.clear(),
                    Some(i) => device.clone_from(&state.microphones[i - 1].id),
                    None => {}
                }
            }
            Source::App { app } => programs(ui, app, "Aplicativo", None, state),
            Source::Desktop { except } => {
                programs(ui, except, "Menos o aplicativo", Some("Sem exceção"), state);
            }
        }
    });
    ui.add_space(4.0);
    remove
}

fn kind(ui: &mut Ui, source: &mut Source) {
    let options = [
        (Source::Mix, "Todas as faixas"),
        (Source::Microphone { device: String::new() }, "Microfone"),
        (Source::App { app: String::new() }, "Um aplicativo"),
        (Source::Desktop { except: String::new() }, "Som do PC"),
    ];
    let same = |other: &Source| std::mem::discriminant(other) == std::mem::discriminant(source);
    let items: Vec<_> = options.iter().map(|o| (o.1.to_string(), same(&o.0))).collect();
    let shown = items.iter().find(|i| i.1).map_or("", |i| i.0.as_str());
    let chosen = list(ui, "Origem", shown, &items);
    if let Some(i) = chosen.filter(|i| !items[*i].1) {
        source.clone_from(&options[i].0);
    }
}

/// The programs with an audio session, and the chosen one even if it is closed.
fn programs(ui: &mut Ui, app: &mut String, label: &str, none: Option<&str>, state: &State) {
    let mut names: Vec<&String> = state.audio_apps.iter().collect();
    if !app.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(app)) {
        names.push(app);
    }
    let names: Vec<String> =
        none.map(|_| String::new()).into_iter().chain(names.into_iter().cloned()).collect();
    let words = |name: &String| match (name.is_empty(), none) {
        (true, Some(none)) => none.to_string(),
        (true, None) => "Escolher".into(),
        _ if none.is_some() && !name.is_empty() => format!("Menos {}", program(name)),
        _ => program(name).to_string(),
    };
    let items: Vec<_> = names.iter().map(|n| (words(n), n.eq_ignore_ascii_case(app))).collect();
    let items = if items.is_empty() {
        vec![("Nenhum programa toca som agora".to_string(), false)]
    } else {
        items
    };
    if let Some(name) = list(ui, label, &words(app), &items).and_then(|i| names.get(i)) {
        app.clone_from(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(source: Source) -> Track {
        Track { name: String::new(), source, enabled: true, gain: 1.0 }
    }

    #[test]
    fn a_program_in_two_tracks_is_noticed() {
        let app = || on(Source::App { app: "Discord.exe".into() });
        let desktop = |except: &str| on(Source::Desktop { except: except.into() });
        assert_eq!(twice(&[app(), desktop("")]), Some((1, "Discord.exe".into())));
        assert_eq!(twice(&[app(), desktop("discord.EXE")]), None);
        assert_eq!(twice(&[on(Source::App { app: String::new() }), desktop("")]), None);
        let mut off = app();
        off.enabled = false;
        assert_eq!(twice(&[off, desktop("")]), None);
    }
}
