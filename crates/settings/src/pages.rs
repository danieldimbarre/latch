//! The pages of the window. Each one starts with a sentence that says what is
//! set, and the control that changes it. What few people need is in the
//! advanced section.

use std::path::PathBuf;

use eframe::egui::{self, CursorIcon, Key, Sense, Ui, WidgetInfo, pos2, vec2};
use latch_core::{
    config::{Buffer, BufferMode, Codec, Config, EncoderPath, Quality, RecordWhen, Resolution},
    hotkey::Hotkey,
    ipc::{Monitor, Request, State},
};

use crate::{
    app::{App, Folder, Link},
    audio,
    bench::{self, Bench},
    length,
    motion::{QUICK, follow_bool},
    theme::{DIM, TEXT, WARN, strong, text},
    widgets::{
        Field, HEIGHT, Kind, Look, Moved, Pressed, Row, Slider, amount, begin_page, button,
        button_width, end_page, field, fold, headline, link, list, note, segments, segments_or,
        sentence, slider, tiles, typed,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Replay,
    Video,
    Audio,
    General,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Replay, Self::Video, Self::Audio, Self::General];

    pub fn title(self) -> &'static str {
        match self {
            Self::Replay => "Replay",
            Self::Video => "Vídeo",
            Self::Audio => "Áudio",
            Self::General => "Geral",
        }
    }

    /// Whether changes on this page wait for the Apply button.
    pub fn waits(self, used: &Config, draft: &Config) -> bool {
        waits(used, draft, |to, from| match self {
            Self::Replay => {
                to.buffer.clone_from(&from.buffer);
                to.save.clone_from(&from.save);
            }
            Self::Video => {
                (to.capture, to.video) = (from.capture.clone(), from.video.clone());
            }
            Self::Audio => to.audio.clone_from(&from.audio),
            Self::General => to.behaviour.clone_from(&from.behaviour),
        })
    }
}

/// Whether the part of the draft that `take` copies needs a new recording.
pub fn waits(used: &Config, draft: &Config, take: impl FnOnce(&mut Config, &Config)) -> bool {
    let mut one = used.clone();
    take(&mut one, draft);
    used.restarts_recording(&one)
}

pub fn show(app: &mut App, ui: &mut Ui) {
    // Taken out for the time of the call, so that a page can change the draft
    // while it reads what the daemon said.
    let Link::Online(state) = std::mem::replace(&mut app.link, Link::Connecting) else { return };
    begin_page(ui);
    match app.page {
        Page::Replay => replay(app, ui, &state),
        Page::Video => video(app, ui, &state),
        Page::Audio => audio::show(app, ui, &state),
        Page::General if app.bench.is_some() => bench::show(app, ui, &state),
        Page::General => general(app, ui, &state),
    }
    end_page(ui);
    app.link = Link::Online(state);
}

pub fn clock(seconds: u32) -> String {
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

/// With the decimal comma of Portuguese, and only if there is something after it.
pub fn size(mb: f64) -> String {
    let gb = mb / 1024.0;
    if gb < 0.995 {
        format!("{mb:.0} MB")
    } else if (gb - gb.round()).abs() < 0.05 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.1} GB").replace('.', ",")
    }
}

/// Reads "1,5 GB", "512 MB" or a plain number. A small one means gigabytes.
fn read_size(words: &str) -> Option<u32> {
    let words = words.trim().to_lowercase().replace(',', ".");
    let end = words.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(words.len());
    let number: f64 = words[..end].parse().ok()?;
    let mb = match words[end..].trim() {
        "gb" | "g" => number * 1024.0,
        "mb" | "m" => number,
        "" if number < 128.0 => number * 1024.0,
        "" => number,
        _ => return None,
    };
    (mb >= 1.0).then_some(mb.min(256.0 * 1024.0).round() as u32)
}

/// Megabytes at which the sliders for memory rest.
const AMOUNTS: [u32; 14] =
    [128, 256, 512, 1024, 1536, 2048, 3072, 4096, 6144, 8192, 12288, 16384, 32768, 65536];

fn megabytes(ui: &mut Ui, row: Row, name: &str, value: &mut u32) {
    row.show(ui, |ui| {
        ui.push_id(name, |ui| {
            let words = size(*value as f64);
            amount(ui, name, value, &AMOUNTS, &words, read_size);
        });
    });
}

fn replay(app: &mut App, ui: &mut Ui, state: &State) {
    let used = state.config.clone();
    duration(app, ui, state);
    hotkey(app, ui, state, 0, "Atalho para salvar", "");

    let draft = &app.draft;
    let of_buffer = |take: fn(&mut Config, &Config)| waits(&used, draft, take);
    let folder_waits = of_buffer(|to, from| to.save.dir.clone_from(&from.save.dir));
    let mode_waits = of_buffer(|to, from| to.buffer.mode = from.buffer.mode);
    let ram_waits = of_buffer(|to, from| to.buffer.ram_mb = from.buffer.ram_mb);
    let free_waits = of_buffer(|to, from| to.buffer.keep_free_mb = from.buffer.keep_free_mb);
    let max_waits = of_buffer(|to, from| to.buffer.max_mb = from.buffer.max_mb);
    let place_waits = of_buffer(|to, from| to.buffer.dir.clone_from(&from.buffer.dir));

    let mut pick = None;
    let own = &app.draft.save.dir;
    let folder = if own.as_os_str().is_empty() { state.clip_folder.clone() } else { shown(own) };
    Row::new("Pasta dos clipes", "").waits(folder_waits).show(ui, |ui| {
        let width = ui.available_width() - 12.0 - button_width(ui, "Abrir");
        ui.allocate_ui(vec2(width, HEIGHT), |ui| {
            let pressed = field(
                ui,
                Field {
                    label: "Pasta dos clipes",
                    value: &folder,
                    empty: "",
                    action: "Alterar",
                    extra: "",
                    active: false,
                },
            );
            if pressed == Pressed::Main {
                pick = Some(Folder::Clips);
            }
        });
        ui.add_space(12.0);
        if button(ui, Kind::Normal, "Abrir").clicked() {
            let _ = std::process::Command::new("explorer.exe").arg(&folder).spawn();
        }
    });
    Row::new("Uma pasta para cada jogo", "").toggle(ui, &mut app.draft.save.game_folders);

    let buffer = &mut app.draft.buffer;
    let hint = match buffer.mode {
        BufferMode::Ram => "Não escreve no SSD, mas sobra menos para os jogos.",
        BufferMode::Hybrid => "Usa a memória que sobra e completa com o SSD.",
        BufferMode::Disk => "Quase não usa memória e escreve no SSD o tempo todo.",
    };
    Row::new("Onde guardar enquanto grava", hint).waits(mode_waits).show(ui, |ui| {
        let options = [
            (BufferMode::Ram, "Memória"),
            (BufferMode::Hybrid, "Misto"),
            (BufferMode::Disk, "SSD"),
        ];
        segments(ui, &mut buffer.mode, &options, |_| true);
    });
    fold(ui, "Limites de memória e pasta temporária", |ui| {
        ui.add_enabled_ui(buffer.mode == BufferMode::Hybrid, |ui| {
            let row = Row::new("Memória máxima", "O replay nunca usa mais do que isto.");
            megabytes(ui, row.waits(ram_waits), "Memória máxima", &mut buffer.ram_mb);
            let row =
                Row::new("Memória livre para jogos", "Se sobrar menos, o replay cede a dele.");
            let row = row.waits(free_waits);
            megabytes(ui, row, "Memória livre para jogos", &mut buffer.keep_free_mb);
        });
        let row = Row::new("Tamanho máximo do replay", "Ao chegar aqui, o replay fica mais curto.");
        megabytes(ui, row.waits(max_waits), "Tamanho máximo do replay", &mut buffer.max_mb);
        ui.add_enabled_ui(buffer.mode != BufferMode::Ram, |ui| {
            Row::new("Pasta temporária", "").waits(place_waits).show(ui, |ui| {
                let own = !buffer.dir.as_os_str().is_empty();
                let pressed = field(
                    ui,
                    Field {
                        label: "Pasta temporária",
                        value: &if own { shown(&buffer.dir) } else { "Junto dos clipes".into() },
                        empty: "",
                        action: "Alterar",
                        extra: if own { "Restaurar" } else { "" },
                        active: false,
                    },
                );
                match pressed {
                    Pressed::Main => pick = Some(Folder::Buffer),
                    Pressed::Extra => buffer.dir = PathBuf::new(),
                    Pressed::Nothing => {}
                }
            });
        });
    });
    if let Some(folder) = pick {
        app.pick(ui.ctx(), folder);
    }
}

fn shown(path: &std::path::Path) -> String {
    path.display().to_string()
}

/// The length: a sentence whose end can be typed, a slider and what it costs.
fn duration(app: &mut App, ui: &mut Ui, state: &State) {
    let seconds = app.draft.buffer.seconds;
    let (article, value) = length::words(seconds);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    let lead = sentence(ui, &[(&format!("Guardar {article} "), false)]);
    let left = rect.left() + lead.size().x;
    let whole = format!("Guardar {article} {value}");
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Heading, true, &whole));
    ui.painter().galley(rect.min, lead, DIM);
    let width = sentence(ui, &[(&value, true)]).size().x;
    let place = egui::Rect::from_min_size(pos2(left, rect.top()), vec2(width, 52.0));
    let id = ui.scope_id().with("length");
    if let Some(words) = typed(ui, id, place, Look::Large, &value, "Duração do replay")
        && let Some(new) = length::parse(&words)
    {
        app.draft.buffer.seconds = new;
    }
    ui.add_space(20.0);
    let ticks: Vec<f32> = length::STOPS.iter().map(|s| length::place(s.0)).collect();
    let rail = ui.available_rect_before_wrap().x_range();
    let moved = slider(
        ui,
        Slider {
            label: "Duração do replay em segundos",
            value: seconds as f64,
            place: length::place(seconds),
            width: ui.available_width(),
            handle: vec2(12.0, 32.0),
            ticks: &ticks,
        },
    );
    match moved {
        Some(Moved::To(place)) => app.draft.buffer.seconds = length::at(place),
        Some(Moved::Step(up)) => app.draft.buffer.seconds = length::step(seconds, up),
        None => {}
    }
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    for ((stop, name), tick) in length::STOPS.iter().zip(&ticks) {
        let chosen = *stop == seconds;
        let font = if chosen { strong(16.0) } else { text(16.0) };
        let words = ui.painter().layout_no_wrap((*name).into(), font, TEXT);
        let half = words.size().x / 2.0;
        let x = egui::lerp(rail, *tick).clamp(row.left() + half, row.right() - half);
        let area = egui::Rect::from_center_size(pos2(x, row.center().y), vec2(72.0, 40.0));
        let area = area.intersect(row.expand2(vec2(8.0, 4.0)));
        let response = ui.interact(area, id.with(name), Sense::click());
        response.widget_info(|| WidgetInfo::selected(egui::Role::RadioButton, true, chosen, *name));
        if response.clicked() {
            app.draft.buffer.seconds = *stop;
        }
        let near = chosen || response.hovered() || response.has_focus();
        let near = follow_bool(ui.ctx(), response.id.with("hover"), near, QUICK);
        let at = pos2(x - half, row.center().y - words.size().y / 2.0);
        ui.painter().galley_with_override_text_color(at, words, DIM.lerp_to_gamma(TEXT, near));
        response.on_hover_cursor(CursorIcon::PointingHand);
    }
    ui.add_space(10.0);
    cost(app, ui, state);
    ui.add_space(20.0);
}

/// How many seconds the limit leaves of the replay, at `rate` megabytes per
/// second. `None` if all of it fits.
fn shortened(buffer: &Buffer, rate: f64) -> Option<u32> {
    let seconds = (buffer.max_mb as f64 / rate) as u32;
    let round = if seconds < 60 { seconds } else { seconds / 60 * 60 };
    (seconds < buffer.seconds).then_some(round)
}

/// Whether enough is held to judge the size of the replay in use: a minute, all
/// of it, or most of what its limit allows.
fn measured(buffer: &Buffer, held: u32, rate: f64) -> bool {
    let full = (buffer.max_mb as f64 / rate * 0.75) as u32;
    rate > 0.0 && held >= 60.min(buffer.seconds).min(full)
}

/// What the replay takes up at its full length, measured on what is held now.
fn cost(app: &mut App, ui: &mut Ui, state: &State) {
    let (used, status) = (&state.config, &state.status);
    let buffer = &mut app.draft.buffer;
    let per_second = status.bitrate_kbps as f64 * 1000.0 / 8.0 / (1024.0 * 1024.0);
    // Other video settings have another bitrate.
    let known = measured(&used.buffer, status.buffered_seconds, per_second)
        && (&used.capture, &used.video) == (&app.draft.capture, &app.draft.video);
    let limit = buffer.max_mb as f64;
    // The buffer keeps up to 8 seconds more than the replay, if there is room.
    let total = per_second * (buffer.seconds as f64 + 8.0);
    if known && let Some(seconds) = shortened(buffer, per_second) {
        let fits = length::name(seconds);
        let verb = if fits.starts_with("1 ") { "cabe" } else { "cabem" };
        let words = format!("No limite de {} {verb} cerca de {fits}.", size(limit));
        let rect = note(ui, WARN, &words);
        // With some room, because a game takes more space than a desktop.
        let enough = AMOUNTS.into_iter().find(|a| *a as f64 >= total * 1.2);
        let enough = enough.unwrap_or(AMOUNTS[AMOUNTS.len() - 1]);
        let at = pos2(rect.right() + 12.0, rect.center().y);
        let words = format!("Aumentar para {}", size(enough as f64));
        if enough > buffer.max_mb && link(ui, at, 14.0, &words).clicked() {
            buffer.max_mb = enough;
        }
        return;
    }
    let total = total.min(limit);
    let held = match buffer.mode {
        BufferMode::Ram => " na memória".into(),
        BufferMode::Disk => " no SSD".into(),
        BufferMode::Hybrid if total <= buffer.ram_mb as f64 => " na memória".into(),
        BufferMode::Hybrid => {
            format!(": até {} na memória e o resto no SSD", size(buffer.ram_mb as f64))
        }
    };
    // A low bitrate comes from a still desktop. A game needs more.
    let more = if status.bitrate_kbps < 8_000 { " Jogos ocupam mais." } else { "" };
    let before = length::name(used.buffer.seconds);
    let total = size(total);
    let words = match (known, buffer.seconds != used.buffer.seconds) {
        (true, false) => format!("No ritmo de agora, ocupa cerca de {total}{held}.{more}"),
        (true, true) => {
            format!("Em uso agora: {before}. Com a mudança, ocupa cerca de {total}.{more}")
        }
        (false, true) => format!("Em uso agora: {before}."),
        (false, false) => String::new(),
    };
    note(ui, DIM, &words);
}

/// The usual frame rates, and the one in the configuration if it is another.
fn rates(fps: u32) -> Vec<(u32, String)> {
    let mut rates = vec![30, 60, 90, 120];
    if !rates.contains(&fps) {
        rates.push(fps);
        rates.sort_unstable();
    }
    rates.into_iter().map(|r| (r, r.to_string())).collect()
}

fn video(app: &mut App, ui: &mut Ui, state: &State) {
    let used = state.config.clone();
    let of_video = |take: fn(&mut Config, &Config)| waits(&used, &app.draft, take);
    let fps_waits = of_video(|to, from| to.capture.fps = from.capture.fps);
    let monitor_waits = of_video(|to, from| to.capture.monitor.clone_from(&from.capture.monitor));
    let cursor_waits = of_video(|to, from| to.capture.cursor = from.capture.cursor);
    let size_waits = of_video(|to, from| to.video.resolution = from.video.resolution);
    let stretch_waits = of_video(|to, from| to.video.stretch = from.video.stretch);
    let codec_waits = of_video(|to, from| to.video.codec = from.video.codec);
    let path_waits = of_video(|to, from| to.video.encoder = from.video.encoder);
    let ten_waits = of_video(|to, from| to.video.ten_bit = from.video.ten_bit);
    let full_waits = of_video(|to, from| to.video.full_colour = from.video.full_colour);
    let skip_waits = of_video(|to, from| to.capture.skip_static = from.capture.skip_static);

    // Known only for the settings in use.
    let refused = |has: Option<bool>| has == Some(false) && used.video == app.draft.video;
    let (eight, common) = (refused(state.status.ten_bit), refused(state.status.full_colour));

    let (capture, video) = (&mut app.draft.capture, &mut app.draft.video);
    let quality = match video.quality {
        Quality::Economy => "leve",
        Quality::Balanced => "média",
        Quality::High => "alta",
        Quality::Maximum => "máxima",
    };
    let fps = format!("{} fps", capture.fps);
    headline(
        ui,
        &[("Gravar em qualidade ", false), (quality, true), (", a ", false), (&fps, true)],
    );
    ui.add_space(20.0);
    let options = [
        (Quality::Economy, "Leve", "Menor arquivo"),
        (Quality::Balanced, "Média", "Boa para enviar"),
        (Quality::High, "Alta", "Boa para editar"),
        (Quality::Maximum, "Máxima", "Maior arquivo"),
    ];
    tiles(ui, &mut video.quality, &options);
    ui.add_space(12.0);
    note(ui, DIM, "A qualidade muda o tamanho do vídeo. O peso no jogo é praticamente o mesmo.");
    ui.add_space(20.0);

    Row::new("Quadros por segundo", "").waits(fps_waits).show(ui, |ui| {
        let rates = rates(capture.fps);
        let options: Vec<_> = rates.iter().map(|r| (r.0, r.1.as_str())).collect();
        segments(ui, &mut capture.fps, &options, |_| true);
    });
    let hint = "Da tela usa o tamanho dela quando a gravação começa. Esticar pede um tamanho fixo.";
    Row::new("Tamanho do vídeo", hint).waits(size_waits).show(ui, |ui| {
        let options = [
            (Resolution::Screen, "Da tela"),
            (Resolution::P720, "720p"),
            (Resolution::P1080, "1080p"),
            (Resolution::P1440, "1440p"),
        ];
        let stretch = video.stretch;
        let possible = |size| !stretch || size != Resolution::Screen;
        let why = "Com Esticar, o vídeo precisa de um tamanho fixo";
        segments_or(ui, &mut video.resolution, &options, possible, why);
    });
    let hint = "Para um jogo esticado, como em 1440 × 1080. Preenche o vídeo em qualquer formato.";
    Row::new("Imagem em outro formato", hint).waits(stretch_waits).show(ui, |ui| {
        let options = [(false, "Barras pretas"), (true, "Esticar")];
        segments(ui, &mut video.stretch, &options, |_| true);
    });
    // A size that follows the screen would take the shape of the game, which
    // leaves nothing to stretch.
    if video.stretch && video.resolution == Resolution::Screen {
        let chosen = |m: &&Monitor| match capture.monitor.is_empty() {
            true => m.primary,
            false => m.id == capture.monitor,
        };
        let screen = state.monitors.iter().find(chosen).map(|m| (m.width, m.height));
        let sizes = [Resolution::P720, Resolution::P1080, Resolution::P1440];
        let same = sizes.into_iter().find(|size| size.size() == screen);
        video.resolution = same.unwrap_or(Resolution::P1080);
    }
    Row::new("Monitor", "").waits(monitor_waits).show(ui, |ui| {
        let main = state.monitors.iter().find(|m| m.primary);
        let main = main
            .map_or("Principal".to_string(), |m| format!("Principal, {} × {}", m.width, m.height));
        let mut items = vec![(main, capture.monitor.is_empty())];
        for m in &state.monitors {
            let name = format!("{}, {} × {}", m.name, m.width, m.height);
            items.push((name, m.id == capture.monitor));
        }
        let shown = items.iter().find(|i| i.1).map_or("Desconectado", |i| i.0.as_str());
        match list(ui, "Monitor", shown, &items) {
            Some(0) => capture.monitor.clear(),
            Some(i) => capture.monitor.clone_from(&state.monitors[i - 1].id),
            None => {}
        }
    });
    Row::new("Mostrar o cursor", "").waits(cursor_waits).toggle(ui, &mut capture.cursor);
    // An empty list means that the daemon could not find out.
    let unknown = state.codecs.is_empty();
    fold(ui, "Codec, acesso à placa, cores", |ui| {
        let hint = match video.codec {
            Codec::Av1 => "A melhor imagem por megabyte.",
            Codec::Hevc => "Quase igual ao AV1, com arquivos maiores. O único com cor completa.",
            Codec::H264 => "Abre em qualquer programa, com arquivos bem maiores.",
        };
        Row::new("Codec", hint).waits(codec_waits).show(ui, |ui| {
            let options = [(Codec::Av1, "AV1"), (Codec::Hevc, "HEVC"), (Codec::H264, "H.264")];
            let possible = |c| unknown || state.codecs.contains(&c);
            segments(ui, &mut video.codec, &options, possible);
        });
        let hint = match video.encoder {
            EncoderPath::Auto => "O caminho mais leve, feito pelo fabricante.",
            EncoderPath::Windows => "Para quando o caminho direto falha. Arquivos maiores.",
        };
        Row::new("Acesso à placa", hint).waits(path_waits).show(ui, |ui| {
            let options = [(EncoderPath::Auto, "Direto"), (EncoderPath::Windows, "Windows")];
            segments(ui, &mut video.encoder, &options, |_| true);
        });
        let known = unknown || state.full_colour;
        let full = known && video.allows_full_colour();
        let hint = if full && video.full_colour && common {
            "A placa recusou com estas opções. Está gravando com a cor comum."
        } else if full {
            "Letras e bordas coloridas como na tela. Pesa um pouco mais no jogo, e nem todo \
             programa abre."
        } else if known {
            "Só existe em HEVC com acesso direto."
        } else {
            "Não existe nesta placa."
        };
        ui.add_enabled_ui(full, |ui| {
            // Shown as off where it does not work, but the choice stays.
            let mut on = video.full_colour && full;
            Row::new("Cor completa", hint).waits(full_waits).toggle(ui, &mut on);
            if full {
                video.full_colour = on;
            }
        });
        let ten = video.allows_ten_bit();
        let hint = if !ten {
            "Não existe em H.264."
        } else if video.ten_bit && eight {
            "A placa recusou com estas opções. Está gravando em 8 bits."
        } else {
            "Tons um pouco mais fiéis, mas pesa mais no jogo do que subir a qualidade."
        };
        ui.add_enabled_ui(ten, |ui| {
            let mut on = video.ten_bit && ten;
            Row::new("Cor de 10 bits", hint).waits(ten_waits).toggle(ui, &mut on);
            if ten {
                video.ten_bit = on;
            }
        });
        let hint = "Gasta menos com a tela parada. Desligue se o seu editor não aceitar taxa de \
                    quadros variável.";
        let row = Row::new("Pular quadros repetidos", hint).waits(skip_waits);
        row.toggle(ui, &mut capture.skip_static);
    });
}

fn general(app: &mut App, ui: &mut Ui, state: &State) {
    let behaviour = &mut app.draft.behaviour;
    let when = match behaviour.record {
        RecordWhen::Always => "o tempo todo",
        RecordWhen::Fullscreen => "só com jogo em tela cheia",
    };
    headline(ui, &[("Gravar ", false), (when, true)]);
    ui.add_space(20.0);
    let options = [
        (RecordWhen::Always, "Sempre", "Jogos, programas e área de trabalho"),
        (RecordWhen::Fullscreen, "Só em jogos", "Fica em espera até um jogo cobrir o monitor"),
    ];
    tiles(ui, &mut behaviour.record, &options);
    ui.add_space(20.0);
    let hint = "Testa a placa e o disco e sugere o melhor codec e onde guardar.";
    Row::new("Configurar para este PC", hint).show(ui, |ui| {
        if button(ui, Kind::Normal, "Testar este PC").clicked() {
            app.bench = Some(Bench::start(ui.ctx(), &app.draft, state));
        }
    });
    let behaviour = &mut app.draft.behaviour;
    Row::new("Iniciar com o Windows", "Só o ícone na bandeja, sem abrir janela.")
        .toggle(ui, &mut behaviour.autostart);
    Row::new("Som ao salvar", "").toggle(ui, &mut app.draft.save.sound);
    hotkey(app, ui, state, 1, "Salvar só os últimos 30 segundos", "");
    hotkey(app, ui, state, 2, "Pausar ou continuar", "");
    let hint = "Para a gravação e apaga o que está guardado.";
    Row::new("Encerrar o gravador", hint).show(ui, |ui| {
        let asked = app.quit_asked.is_some_and(|at| at.elapsed().as_secs_f32() < 3.0);
        if button(ui, Kind::Normal, if asked { "Confirmar" } else { "Encerrar" }).clicked() {
            if asked {
                app.send(Request::Quit);
                app.quit_asked = None;
            } else {
                app.quit_asked = Some(std::time::Instant::now());
            }
        }
        if asked {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
        }
    });
}

/// A shortcut as it is shown, such as "Alt + F10".
pub fn spaced(shortcut: &str) -> String {
    shortcut.replace('+', " + ")
}

/// What the keys of one frame say to a shortcut field that waits: a shortcut,
/// `Some(None)` to keep the old one, or `None` to go on waiting.
fn answer(events: &[egui::Event], down: impl Fn(Key) -> bool) -> Option<Option<Hotkey>> {
    // Down now, or at some point of this frame.
    let held = |wanted: Key| {
        down(wanted)
            || events.iter().any(|e| matches!(e, egui::Event::Key { key, .. } if *key == wanted))
    };
    let (right_alt, win) = (held(Key::AltRight), held(Key::SuperLeft) || held(Key::SuperRight));
    events.iter().find_map(|event| {
        let &egui::Event::Key { key, physical_key, pressed, modifiers: m, .. } = event else {
            return None;
        };
        // Ctrl+C, Shift+Insert and similar arrive as clipboard events. Their
        // key only shows when it is released, and so does Print Screen. Any
        // other release may be of the key that opened the field.
        if !pressed && !(m.ctrl || m.shift || key == Key::PrintScreen) {
            return None;
        }
        if key == Key::Escape {
            return Some(None);
        }
        // For AltGr, the right Alt of many layouts, winit reports neither Ctrl
        // nor Alt, but Windows sees both. Without them the shortcut would be
        // the key alone, and no other program would receive that key.
        let altgr = right_alt && !m.alt;
        let prefix = [
            (m.ctrl || altgr, "Ctrl+"),
            (m.alt || altgr, "Alt+"),
            (m.shift, "Shift+"),
            (win, "Win+"),
        ];
        let prefix: String = prefix.iter().filter(|m| m.0).map(|m| m.1).collect();
        // Shift turns the digit row into symbols, so the physical key is used.
        let digit = physical_key.filter(|k| k.name().bytes().all(|b| b.is_ascii_digit()));
        // Ctrl or Alt alone is no shortcut, so the field keeps waiting.
        let mut keys = [Some(key), digit].into_iter().flatten();
        keys.find_map(|key| Hotkey::parse(&format!("{prefix}{}", key.name()))).map(Some)
    })
}

fn hotkey(app: &mut App, ui: &mut Ui, state: &State, index: usize, name: &str, hint: &str) {
    let waiting = app.capturing == Some(index);
    let shortcuts = &mut app.draft.hotkeys;
    let all = [&mut shortcuts.save, &mut shortcuts.save_short, &mut shortcuts.toggle];
    if waiting && let Some(chosen) = ui.input(|i| answer(&i.events, |k| i.keys_down.contains(&k))) {
        app.capturing = None;
        if let Some(new) = chosen {
            *all[index] = new.to_string();
        }
    }
    let twice = !all[index].is_empty() && all.iter().filter(|s| **s == all[index]).count() > 1;
    let shortcut = &mut *all[index];
    let risky = Hotkey::parse(shortcut).is_some_and(Hotkey::is_risky);
    let taken = state.status.taken.contains(shortcut);
    let hint = if twice {
        "O mesmo atalho está em outra ação do Latch."
    } else if taken {
        "Outro programa já usa esse atalho."
    } else if risky {
        "Fácil de apertar sem querer. Combine com Ctrl ou Alt."
    } else {
        hint
    };
    Row::new(name, hint).warns(twice || taken || risky).show(ui, |ui| {
        let pressed = field(
            ui,
            Field {
                label: name,
                value: &if waiting { String::new() } else { spaced(shortcut) },
                empty: if waiting { "Aperte as teclas. Esc cancela." } else { "Sem atalho" },
                action: match (waiting, shortcut.is_empty()) {
                    (true, true) => "",
                    (true, false) => "Remover",
                    (false, true) => "Definir",
                    (false, false) => "Alterar",
                },
                extra: "",
                active: waiting,
            },
        );
        if pressed == Pressed::Main {
            if waiting {
                shortcut.clear();
            }
            app.capturing = if waiting { None } else { Some(index) };
        } else if waiting && ui.input(|i| i.pointer.any_click()) {
            app.capturing = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_replay_that_does_not_fit_is_shortened() {
        let shortened = |seconds, max_mb, rate| {
            super::shortened(&Buffer { seconds, max_mb, ..Buffer::default() }, rate)
        };
        // There is only no room for what the buffer keeps on top.
        assert_eq!((shortened(60, 256, 4.0), shortened(1200, 6144, 5.1)), (None, None));
        assert_eq!((shortened(60, 256, 4.4), shortened(1200, 6144, 5.2)), (Some(58), Some(1140)));
    }

    #[test]
    fn a_full_buffer_is_enough_to_judge() {
        let measured = |seconds, max_mb, held, rate| {
            super::measured(&Buffer { seconds, max_mb, ..Buffer::default() }, held, rate)
        };
        // The limit never lets these reach a minute or their own length.
        assert!(measured(60, 256, 56, 4.5) && measured(30, 128, 28, 4.3));
        assert!(measured(1200, 6144, 60, 5.2) && !measured(1200, 6144, 59, 5.2));
        assert!(measured(30, 256, 30, 1.0) && !measured(30, 256, 29, 1.0));
        assert!(!measured(1200, 6144, 1200, 0.0));
    }

    #[test]
    fn sizes_can_be_read_and_typed() {
        for (mb, words) in [(512, "512 MB"), (1024, "1 GB"), (1536, "1,5 GB"), (6144, "6 GB")] {
            assert_eq!(size(mb as f64), words);
            assert_eq!(read_size(words), Some(mb));
        }
        assert_eq!(
            (read_size("2"), read_size("700"), read_size("1.5g")),
            (Some(2048), Some(700), Some(1536))
        );
        for words in ["", "muito", "0", "3 TB"] {
            assert_eq!(read_size(words), None, "{words}");
        }
    }

    #[test]
    fn a_shortcut_is_read_from_the_keys() {
        use eframe::egui::Modifiers;

        const NONE: Modifiers = Modifiers::NONE;
        const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..NONE };
        const ALT: Modifiers = Modifiers { alt: true, ..NONE };
        const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };
        let event = |key, physical_key, pressed, modifiers| egui::Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers,
        };
        let down = |key, m| event(key, None, true, m);
        let up = |key, m| event(key, None, false, m);
        let said =
            |events: &[egui::Event]| answer(events, |_| false).map(|a| a.map(|h| h.to_string()));
        let takes = |events: &[egui::Event], text: &str| {
            assert_eq!(said(events), Some(Some(text.into())), "{text}");
        };
        // A modifier alone is no answer. The key may follow in the same frame.
        assert_eq!(said(&[down(Key::AltLeft, ALT)]), None);
        assert_eq!(said(&[down(Key::ControlLeft, CTRL)]), None);
        assert_eq!(said(&[down(Key::ShiftLeft, SHIFT)]), None);
        takes(&[down(Key::AltLeft, ALT), down(Key::X, ALT)], "Alt+X");
        takes(&[down(Key::K, CTRL)], "Ctrl+K");
        takes(&[down(Key::F9, NONE)], "F9");
        // Copy, cut and paste only show the key when it is let go.
        takes(&[egui::Event::Copy, up(Key::C, CTRL)], "Ctrl+C");
        takes(&[egui::Event::Cut, up(Key::X, CTRL)], "Ctrl+X");
        takes(&[up(Key::V, CTRL)], "Ctrl+V");
        takes(&[up(Key::Insert, SHIFT)], "Shift+Insert");
        // Shift turns a digit into a symbol.
        let symbol = event(Key::Exclamationmark, Some(Key::Num1), true, SHIFT);
        takes(&[symbol], "Shift+1");
        // AltGr hides Ctrl and Alt, in the frame of the key or before it. On a
        // layout without AltGr the right Alt is only Alt.
        takes(&[down(Key::AltRight, NONE), down(Key::X, NONE)], "Ctrl+Alt+X");
        let before = answer(&[down(Key::X, NONE)], |k| k == Key::AltRight);
        assert_eq!(before.flatten().map(|h| h.to_string()), Some("Ctrl+Alt+X".into()));
        takes(&[down(Key::AltRight, ALT), down(Key::X, ALT)], "Alt+X");
        takes(&[down(Key::SuperLeft, NONE), down(Key::J, NONE)], "Win+J");
        assert_eq!(said(&[down(Key::AltRight, NONE)]), None);
        // The key that opened the field, and keys without a name, change nothing.
        assert_eq!(said(&[up(Key::Space, NONE)]), None);
        assert_eq!(said(&[down(Key::Comma, ALT)]), None);
        assert_eq!(said(&[down(Key::Escape, NONE)]), Some(None));
    }

    #[test]
    fn only_the_page_with_the_change_is_marked() {
        let used = Config::default();
        let mut draft = used.clone();
        draft.video.quality = Quality::Maximum;
        draft.behaviour.record = RecordWhen::Fullscreen;
        draft.audio.tracks[0].gain = 0.5;
        let marked: Vec<_> = Page::ALL.into_iter().filter(|p| p.waits(&used, &draft)).collect();
        assert_eq!(marked, [Page::Video]);
    }
}
