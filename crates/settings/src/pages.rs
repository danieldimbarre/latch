//! The pages of the window.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, ComboBox, DragValue, Key, Layout, RichText, Slider, TextEdit, Ui, vec2,
};
use latch_core::{
    config::{BufferMode, Codec, Quality, RecordWhen, Source, Track},
    hotkey::Hotkey,
    ipc::{Request, State, Status},
};

use crate::{
    app::{App, Folder, Link},
    theme::Palette,
    widgets::{card, heading, line, meter, note, primary, ring, row, segments, toggle},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Recording,
    Buffer,
    Audio,
    Clips,
    System,
}

impl Page {
    pub const ALL: [Self; 6] =
        [Self::Home, Self::Recording, Self::Buffer, Self::Audio, Self::Clips, Self::System];

    pub fn title(self) -> &'static str {
        match self {
            Self::Home => "Início",
            Self::Recording => "Gravação",
            Self::Buffer => "Buffer",
            Self::Audio => "Áudio",
            Self::Clips => "Clipes e atalhos",
            Self::System => "Sistema",
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    // Taken out for the time of the call, so that a page can change the draft
    // while it reads what the daemon said.
    let Link::Online(state) = std::mem::replace(&mut app.link, Link::Connecting) else { return };
    heading(ui, app.page.title());
    match app.page {
        Page::Home => home(app, ui, &state),
        Page::Recording => recording(app, ui, &state),
        Page::Buffer => buffer(app, ui, &state),
        Page::Audio => audio(app, ui, &state),
        Page::Clips => clips(app, ui, &state),
        Page::System => system(app, ui, &state),
    }
    app.link = Link::Online(state);
}

fn clock(seconds: u32) -> String {
    match seconds / 3600 {
        0 => format!("{:02}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

/// With the decimal comma of Portuguese.
fn decimal(value: f64, digits: usize) -> String {
    format!("{value:.digits$}").replace('.', ",")
}

fn size(mb: f64) -> String {
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{} GB", decimal(mb / 1024.0, 1)) }
}

fn home(app: &mut App, ui: &mut Ui, state: &State) {
    let p = Palette::of(ui);
    let (config, status) = (&state.config, &state.status);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let total = config.buffer.seconds;
            let share = status.buffered_seconds as f32 / total as f32;
            let active = status.recording;
            let filled = clock(status.buffered_seconds.min(total));
            ring(ui, 190.0, share, active, &filled, &format!("de {}", clock(total)));
            ui.add_space(22.0);
            ui.vertical(|ui| {
                ui.add_space(8.0);
                let (color, text) = match status {
                    Status { error: Some(_), .. } => (p.bad, "Com problema"),
                    Status { paused: true, .. } => (p.warn, "Pausado"),
                    Status { recording: true, .. } => (p.live, "Gravando"),
                    _ => (p.dim, "Aguardando"),
                };
                ui.label(RichText::new(text).size(20.0).color(color));
                if let Some(e) = &status.error {
                    note(ui, p.bad, e);
                }
                ui.add_space(6.0);
                egui::Grid::new("numbers").num_columns(4).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                    let mut number = |name: &str, value: String| {
                        ui.colored_label(p.dim, name);
                        ui.label(value);
                    };
                    number(
                        "Bitrate",
                        format!("{} Mbps", decimal(status.bitrate_kbps as f64 / 1e3, 1)),
                    );
                    number("Na memória", size(status.ram_mb as f64));
                    ui.end_row();
                    let mut number = |name: &str, value: String| {
                        ui.colored_label(p.dim, name);
                        ui.label(value);
                    };
                    number("Gravado no SSD", size(status.written_mb as f64));
                    number("No disco", size(status.disk_mb as f64));
                    ui.end_row();
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let ready = status.buffered_seconds > 0;
                    ui.add_enabled_ui(ready, |ui| {
                        if primary(ui, "Salvar clipe").clicked() {
                            app.send(Request::Save { seconds: None });
                        }
                        if ui.button("Últimos 30 s").clicked() {
                            app.send(Request::Save { seconds: Some(30) });
                        }
                    });
                    let label = if status.paused { "Continuar" } else { "Pausar" };
                    if ui.button(label).clicked() {
                        app.send(Request::SetPaused(!status.paused));
                    }
                });
            });
        });
    });
    ui.add_space(6.0);
    card(ui, |ui| {
        let tracks = config.audio.tracks.iter().enumerate().filter(|t| t.1.enabled);
        for (i, track) in tracks {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(150.0, 20.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_width(150.0);
                        ui.add(egui::Label::new(&track.name).truncate());
                    },
                );
                let peak = status.levels.get(i).copied().unwrap_or(0.0);
                meter(ui, ui.available_width(), peak);
            });
        }
        if config.audio.tracks.iter().all(|t| !t.enabled) {
            ui.colored_label(p.dim, "Nenhuma faixa de áudio está ligada.");
        }
    });
    ui.add_space(6.0);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 130.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                let name = |clip: &String| {
                    Path::new(clip).file_name().map(|n| n.to_string_lossy().into_owned())
                };
                let last = status.last_clip.as_ref().and_then(name);
                let text = last.unwrap_or_else(|| "Nenhum clipe salvo nesta sessão".into());
                ui.add(egui::Label::new(text).truncate());
                let folder = RichText::new(&state.clip_folder).small().color(p.dim);
                ui.add(egui::Label::new(folder).truncate());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Abrir pasta").clicked() {
                    let _ =
                        std::process::Command::new("explorer.exe").arg(&state.clip_folder).spawn();
                }
            });
        });
    });
}

fn recording(app: &mut App, ui: &mut Ui, state: &State) {
    let capture = &mut app.draft.capture;
    card(ui, |ui| {
        row(ui, "Monitor", "", |ui| {
            let name = |id: &str| {
                let found = state.monitors.iter().find(|m| m.id == id);
                found.map_or_else(
                    || id.to_string(),
                    |m| format!("{} ({}×{})", m.name, m.width, m.height),
                )
            };
            let chosen = if capture.monitor.is_empty() {
                "Principal".to_string()
            } else {
                name(&capture.monitor)
            };
            ComboBox::from_id_salt("monitor").width(260.0).selected_text(chosen).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut capture.monitor, String::new(), "Principal");
                    for m in &state.monitors {
                        ui.selectable_value(&mut capture.monitor, m.id.clone(), name(&m.id));
                    }
                },
            );
        });
        line(ui);
        row(ui, "Quadros por segundo", "", |ui| {
            let options =
                [(30, "30", true), (60, "60", true), (90, "90", true), (120, "120", true)];
            segments(ui, &mut capture.fps, &options);
        });
        line(ui);
        row(ui, "Mostrar o cursor", "", |ui| {
            toggle(ui, &mut capture.cursor, "Mostrar o cursor");
        });
        line(ui);
        row(
            ui,
            "Pular quadros repetidos",
            "Usa menos processador com a tela parada. Desligue se o seu editor de vídeo não lidar \
             bem com taxa de quadros variável.",
            |ui| {
                toggle(ui, &mut capture.skip_static, "Pular quadros repetidos");
            },
        );
    });
    ui.add_space(6.0);
    let video = &mut app.draft.video;
    card(ui, |ui| {
        row(
            ui,
            "Codec",
            "AV1 tem a melhor imagem por megabyte. H.264 abre em qualquer lugar.",
            |ui| {
                // An empty list means that the daemon could not find out.
                let has = |c| state.codecs.is_empty() || state.codecs.contains(&c);
                let options = [
                    (Codec::Av1, "AV1", has(Codec::Av1)),
                    (Codec::Hevc, "HEVC", has(Codec::Hevc)),
                    (Codec::H264, "H.264", has(Codec::H264)),
                ];
                segments(ui, &mut video.codec, &options);
            },
        );
        line(ui);
        row(ui, "Qualidade", "Mais qualidade, arquivos maiores.", |ui| {
            let options = [
                (Quality::Economy, "Leve", true),
                (Quality::Balanced, "Média", true),
                (Quality::High, "Alta", true),
                (Quality::Maximum, "Máxima", true),
            ];
            segments(ui, &mut video.quality, &options);
        });
        line(ui);
        let ten = video.codec != Codec::H264;
        row(ui, "Cor de 10 bits", "Degradês mais suaves. Indisponível em H.264.", |ui| {
            ui.add_enabled_ui(ten, |ui| toggle(ui, &mut video.ten_bit, "Cor de 10 bits"));
        });
        video.ten_bit &= ten;
    });
}

fn buffer(app: &mut App, ui: &mut Ui, state: &State) {
    let p = Palette::of(ui);
    let buffer = &mut app.draft.buffer;
    card(ui, |ui| {
        row(ui, "Duração do replay", "", |ui| {
            let mut minutes = buffer.seconds as f64 / 60.0;
            let drag = DragValue::new(&mut minutes)
                .range(0.5..=240.0)
                .speed(0.25)
                .custom_formatter(|v, _| decimal(v, (v.fract() != 0.0) as usize))
                .custom_parser(|text| text.replace(',', ".").parse().ok())
                .suffix(" min");
            if ui.add(drag).changed() {
                buffer.seconds = (minutes * 60.0).round() as u32;
            }
            let mut preset = buffer.seconds;
            let options =
                [(300, "5", true), (600, "10", true), (1200, "20", true), (1800, "30", true)];
            segments(ui, &mut preset, &options);
            buffer.seconds = preset;
        });
        line(ui);
        row(ui, "Onde guardar", "", |ui| {
            let options = [
                (BufferMode::Ram, "Memória", true),
                (BufferMode::Hybrid, "Misto", true),
                (BufferMode::Disk, "Disco", true),
            ];
            segments(ui, &mut buffer.mode, &options);
        });
        note(
            ui,
            p.dim,
            match buffer.mode {
                BufferMode::Ram => {
                    "Tudo na memória. Nada é escrito no SSD até você salvar, mas o jogo tem menos RAM."
                }
                BufferMode::Hybrid => {
                    "Usa a memória que sobra e completa com o SSD. Quando um jogo precisa de RAM, o \
                     Latch devolve a parte dele."
                }
                BufferMode::Disk => "Tudo no SSD. Usa poucos megabytes de memória.",
            },
        );
        if buffer.mode == BufferMode::Hybrid {
            line(ui);
            row(ui, "Memória para o replay", "O máximo que o buffer pode ocupar.", |ui| {
                megabytes(ui, &mut buffer.ram_mb, 64..=8192);
            });
            line(ui);
            row(ui, "Deixar livre para jogos", "Abaixo disso o buffer encolhe.", |ui| {
                megabytes(ui, &mut buffer.keep_free_mb, 512..=16384);
            });
        }
        line(ui);
        row(
            ui,
            "Tamanho máximo",
            "Se a imagem ficar pesada demais, o replay fica mais curto em vez de passar disto.",
            |ui| megabytes(ui, &mut buffer.max_mb, 256..=65536),
        );
    });
    ui.add_space(6.0);
    let mut open = false;
    if buffer.mode != BufferMode::Ram {
        card(ui, |ui| {
            let hint = if buffer.dir.as_os_str().is_empty() {
                "Na pasta dos clipes".into()
            } else {
                buffer.dir.display().to_string()
            };
            let mut reset = false;
            row(ui, "Pasta do arquivo temporário", &hint, |ui| {
                open = ui.button("Escolher…").clicked();
                reset =
                    !buffer.dir.as_os_str().is_empty() && ui.button("Usar a dos clipes").clicked();
            });
            if reset {
                buffer.dir = PathBuf::new();
            }
        });
        ui.add_space(6.0);
    }
    if open {
        app.pick(ui.ctx(), Folder::Buffer);
    }
    estimate(ui, app, state);
}

fn megabytes(ui: &mut Ui, value: &mut u32, range: std::ops::RangeInclusive<u32>) {
    let slider = Slider::new(value, range)
        .logarithmic(true)
        .step_by(64.0)
        .custom_formatter(|v, _| size(v))
        .custom_parser(|text| {
            let text = text.to_lowercase().replace(',', ".");
            let number: f64 = text.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?;
            Some(if text.contains('g') { number * 1024.0 } else { number })
        });
    ui.add(slider);
}

/// What the settings mean for memory and SSD, from the bitrate measured now. An
/// estimate for a game that is not running would be a guess.
fn estimate(ui: &mut Ui, app: &App, state: &State) {
    let p = Palette::of(ui);
    let rate = state.status.bitrate_kbps as f64;
    if rate <= 0.0 {
        return;
    }
    let buffer = &app.draft.buffer;
    let needed = rate / 8.0 * buffer.seconds as f64 / 1024.0;
    let total = needed.min(buffer.max_mb as f64);
    let ram = match buffer.mode {
        BufferMode::Ram => total,
        BufferMode::Disk => 0.0,
        BufferMode::Hybrid => total.min(buffer.ram_mb as f64),
    };
    card(ui, |ui| {
        ui.label(format!("Com o bitrate de agora, {} Mbps", decimal(rate / 1e3, 1)));
        ui.add_space(2.0);
        let hourly = rate / 8.0 * 3600.0 / 1024.0 * (1.0 - ram / total.max(1.0));
        note(
            ui,
            p.dim,
            format!(
                "O replay completo ocupa {}: {} na memória e {} no disco. O SSD recebe {} por hora.",
                size(total),
                size(ram),
                size(total - ram),
                size(hourly)
            ),
        );
        if needed > total {
            let fits = clock((total / needed * buffer.seconds as f64) as u32);
            note(
                ui,
                p.warn,
                format!("O tamanho máximo só comporta {fits}. Aumente-o ou reduza a qualidade."),
            );
        }
        note(ui, p.dim, "Jogos com muito movimento usam bem mais que a área de trabalho.");
    });
}

fn audio(app: &mut App, ui: &mut Ui, state: &State) {
    let p = Palette::of(ui);
    let audio = &mut app.draft.audio;
    note(
        ui,
        p.dim,
        "Cada item vira uma faixa separada no vídeo. A maioria dos players toca só a primeira.",
    );
    let mut remove = None;
    let same = state.config.audio.tracks.len() == audio.tracks.len();
    for (i, track) in audio.tracks.iter_mut().enumerate() {
        card(ui, |ui| {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    toggle(ui, &mut track.enabled, &format!("Gravar a faixa {}", track.name));
                    let name =
                        TextEdit::singleline(&mut track.name).desired_width(150.0).char_limit(40);
                    ui.add(name.margin(egui::Margin::symmetric(8, 6)));
                    source(ui, &mut track.source, state);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Remover").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(50.0);
                    let mut percent = track.gain * 100.0;
                    let slider =
                        Slider::new(&mut percent, 0.0..=200.0).suffix(" %").max_decimals(0);
                    if ui.add(slider).on_hover_text("Volume da faixa").changed() {
                        track.gain = percent / 100.0;
                    }
                    let peak = state.status.levels.get(i).copied().filter(|_| same).unwrap_or(0.0);
                    meter(ui, ui.available_width(), peak);
                });
            });
        });
    }
    if let Some(i) = remove {
        audio.tracks.remove(i);
    }
    ui.horizontal(|ui| {
        if audio.tracks.len() < 8 && ui.button("Adicionar faixa").clicked() {
            let source = Source::App { app: String::new() };
            audio.tracks.push(Track {
                name: "Nova faixa".into(),
                source,
                enabled: true,
                gain: 1.0,
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let options =
                [(96, "96", true), (128, "128", true), (160, "160", true), (192, "192", true)];
            segments(ui, &mut audio.bitrate_kbps, &options);
            ui.colored_label(p.dim, "kbps por faixa");
        });
    });
    let on = || audio.tracks.iter().filter(|t| t.enabled).map(|t| &t.source);
    let twice = on().any(|desktop| {
        let Source::Desktop { except } = desktop else { return false };
        on().any(|s| matches!(s, Source::App { app } if !app.is_empty() && !app.eq_ignore_ascii_case(except)))
    });
    if twice {
        note(
            ui,
            p.warn,
            "A faixa do desktop também contém um aplicativo que já tem faixa própria. Escolha-o como exceção para não duplicar.",
        );
    }
}

fn source(ui: &mut Ui, source: &mut Source, state: &State) {
    let kind = match source {
        Source::Mix => "Todas as faixas",
        Source::Microphone { .. } => "Microfone",
        Source::App { .. } => "Um aplicativo",
        Source::Desktop { .. } => "Desktop",
    };
    ComboBox::from_id_salt("kind").width(130.0).selected_text(kind).show_ui(ui, |ui| {
        let options = [
            (Source::Mix, "Todas as faixas"),
            (Source::Microphone { device: String::new() }, "Microfone"),
            (Source::App { app: String::new() }, "Um aplicativo"),
            (Source::Desktop { except: String::new() }, "Desktop"),
        ];
        for (option, text) in options {
            let same = std::mem::discriminant(source) == std::mem::discriminant(&option);
            if ui.selectable_label(same, text).clicked() && !same {
                *source = option;
            }
        }
    });
    let width = (ui.available_width() - 100.0).clamp(120.0, 210.0);
    match source {
        Source::Mix => {}
        Source::Microphone { device } => {
            let name = |id: &str| {
                let found = state.microphones.iter().find(|d| d.id == id);
                found.map_or("Desconectado".to_string(), |d| d.name.clone())
            };
            let chosen = if device.is_empty() { "Padrão do Windows".into() } else { name(device) };
            let combo = ComboBox::from_id_salt("device").width(width).truncate();
            combo.selected_text(chosen).show_ui(ui, |ui| {
                ui.selectable_value(device, String::new(), "Padrão do Windows");
                for d in &state.microphones {
                    ui.selectable_value(device, d.id.clone(), &d.name);
                }
            });
        }
        Source::App { app } => program(ui, app, "Escolha o aplicativo", None, width, state),
        Source::Desktop { except } => {
            program(ui, except, "Sem exceção", Some("Sem exceção"), width, state)
        }
    }
}

/// A list of programs with sound, and a field for one that is not running.
fn program(
    ui: &mut Ui,
    app: &mut String,
    empty: &str,
    none: Option<&str>,
    width: f32,
    state: &State,
) {
    let chosen = match (app.is_empty(), none) {
        (true, _) => empty.to_string(),
        (false, Some(_)) => format!("exceto {app}"),
        (false, None) => app.clone(),
    };
    ComboBox::from_id_salt("app").width(width).truncate().selected_text(chosen).show_ui(ui, |ui| {
        if let Some(none) = none {
            ui.selectable_value(app, String::new(), none);
        }
        for name in &state.audio_apps {
            ui.selectable_value(app, name.clone(), name);
        }
        ui.separator();
        ui.add(TextEdit::singleline(app).hint_text("programa.exe").desired_width(width - 20.0));
    });
}

fn clips(app: &mut App, ui: &mut Ui, state: &State) {
    let mut open = false;
    let save = &mut app.draft.save;
    card(ui, |ui| {
        let folder = if save.dir.as_os_str().is_empty() {
            state.clip_folder.clone()
        } else {
            save.dir.display().to_string()
        };
        row(ui, "Pasta dos clipes", &folder, |ui| open = ui.button("Escolher…").clicked());
        line(ui);
        row(ui, "Uma pasta para cada jogo", "", |ui| {
            toggle(ui, &mut save.game_folders, "Uma pasta para cada jogo");
        });
        line(ui);
        row(ui, "Som ao salvar", "", |ui| {
            toggle(ui, &mut save.sound, "Som ao salvar");
        });
    });
    if open {
        app.pick(ui.ctx(), Folder::Clips);
    }
    ui.add_space(6.0);
    card(ui, |ui| {
        let names =
            ["Salvar o replay inteiro", "Salvar os últimos 30 segundos", "Pausar ou continuar"];
        for (i, name) in names.into_iter().enumerate() {
            if i > 0 {
                line(ui);
            }
            hotkey(app, ui, i, name);
        }
    });
}

fn hotkey(app: &mut App, ui: &mut Ui, index: usize, name: &str) {
    let p = Palette::of(ui);
    let capturing = app.capturing == Some(index);
    let keys = &mut app.draft.hotkeys;
    let text = match index {
        0 => &mut keys.save,
        1 => &mut keys.save_short,
        _ => &mut keys.toggle,
    };
    if capturing {
        for event in ui.input(|i| i.events.clone()) {
            let egui::Event::Key { key, pressed: true, modifiers: m, .. } = event else { continue };
            app.capturing = None;
            if key == Key::Escape {
                break;
            }
            let prefix = [(m.ctrl, "Ctrl+"), (m.alt, "Alt+"), (m.shift, "Shift+")];
            let prefix: String = prefix.iter().filter(|m| m.0).map(|m| m.1).collect();
            // A key without a name in Windows keeps the old hotkey.
            if let Some(new) = Hotkey::parse(&format!("{prefix}{}", key.name())) {
                *text = new.to_string();
            }
            break;
        }
    }
    let risky = Hotkey::parse(text).is_some_and(Hotkey::is_risky);
    let hint = if risky { "Fácil de apertar sem querer. Combine com Ctrl ou Alt." } else { "" };
    row(ui, name, hint, |ui| {
        let label = match (capturing, text.is_empty()) {
            (true, _) => "Pressione as teclas…",
            (false, true) => "Definir",
            (false, false) => text.as_str(),
        };
        let mut button = egui::Button::new(label).min_size(vec2(150.0, 30.0));
        if capturing {
            button = button.stroke(egui::Stroke::new(1.5, p.live));
        }
        if ui.add(button).clicked() {
            app.capturing = if capturing { None } else { Some(index) };
        }
        if !text.is_empty() && !capturing && ui.button("Limpar").clicked() {
            text.clear();
        }
    });
}

fn system(app: &mut App, ui: &mut Ui, state: &State) {
    let p = Palette::of(ui);
    let behaviour = &mut app.draft.behaviour;
    card(ui, |ui| {
        row(ui, "Iniciar com o Windows", "Só o ícone na bandeja, sem abrir janela.", |ui| {
            toggle(ui, &mut behaviour.autostart, "Iniciar com o Windows");
        });
        line(ui);
        row(
            ui,
            "Quando gravar",
            "Em tela cheia, o Latch dorme até um jogo cobrir o monitor.",
            |ui| {
                let options = [
                    (RecordWhen::Always, "Sempre", true),
                    (RecordWhen::Fullscreen, "Em tela cheia", true),
                ];
                segments(ui, &mut behaviour.record, &options);
            },
        );
    });
    ui.add_space(6.0);
    card(ui, |ui| {
        let encoder = &state.status.encoder;
        ui.label("Codificador em uso");
        note(ui, p.dim, if encoder.is_empty() { "Nenhum no momento" } else { encoder });
        line(ui);
        row(ui, "Encerrar o Latch", "Para a gravação e descarta o buffer.", |ui| {
            if ui.button("Encerrar").clicked() {
                app.send(Request::Quit);
            }
        });
    });
    note(ui, p.dim, format!("Latch {}", env!("CARGO_PKG_VERSION")));
}
