//! Мини-плеер для macOS.
pub(crate) mod cache;
mod skins;
struct Row {
    id: String,
    title: String,
}

fn library<'a>(
    uid: &str,
    playlists: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
) -> Vec<Row> {
    let mut rows = vec![
        Row {
            id: "wave".into(),
            title: "Моя волна".into(),
        },
        Row {
            id: "likes".into(),
            title: "Мне нравится".into(),
        },
    ];
    let mut seen = std::collections::HashSet::new();
    for (owner, kind, title) in playlists {
        if (owner == uid && kind == "3") || !seen.insert((owner, kind)) {
            continue;
        }
        rows.push(Row {
            id: format!("{owner}:{kind}"),
            title: title.into(),
        });
    }
    rows
}

fn restore(rows: &[Row], id: &str) -> usize {
    rows.iter().position(|r| r.id == id).unwrap_or(0)
}

#[derive(Default)]
struct Choice {
    generation: u64,
    active: usize,
}
impl Choice {
    fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }
    fn complete(&mut self, generation: u64, index: usize) -> bool {
        if generation != self.generation {
            return false;
        }
        self.active = index;
        true
    }
}

// Алгоритм Гёрцеля для 20 полос, без выделений памяти в аудиопотоке.
fn spectrum(samples: &[f32; 512]) -> [i32; 20] {
    [
        1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 15, 19, 24, 30, 38, 48, 62, 85, 120, 170,
    ]
    .map(|bin| {
        let c = 2. * (std::f32::consts::TAU * bin as f32 / 512.).cos();
        let (mut a, mut b) = (0., 0.);
        for &x in samples {
            (a, b) = (x + c * a - b, a);
        }
        let power = (a * a + b * b - c * a * b).max(0.);
        (power.ln_1p() * 1.8).min(16.) as i32
    })
}
use crate::{
    api::{Api, Track},
    config,
    gui::AmpWindow,
    mac,
    player::{After, Cmd, ListKind, Player, Repeat, Source, Status},
};
use slint::winit_030::{
    winit::{
        event::{ElementState, WindowEvent},
        keyboard::{KeyCode, PhysicalKey},
    },
    EventResult, WinitWindowAccessor,
};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode};
use std::{
    fs,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(serde::Serialize, serde::Deserialize)]
struct Settings {
    #[serde(default)]
    skin: String,
    #[serde(default = "default_scale")]
    scale: i32,
    volume: f32,
    source: String,
}

fn default_scale() -> i32 {
    150
}

enum Event {
    Select(usize),
    Command(Box<Cmd>),
    Library(Vec<Row>, bool),
    Loaded(u64, usize, Result<Vec<Track>, String>),
}

fn worker(
    api: Api,
    uid: String,
    tx: mpsc::Sender<Event>,
    requests: mpsc::Receiver<(u64, usize, String)>,
) {
    let own = api.playlists(&uid);
    let saved = api.saved_playlists(&uid);
    let failed = own.is_err() || saved.is_err();
    let lists = own
        .into_iter()
        .flatten()
        .chain(saved.into_iter().flatten())
        .collect::<Vec<_>>();
    let rows = library(
        &uid,
        lists
            .iter()
            .map(|p| (p.uid.as_str(), p.kind.as_str(), p.title.as_str())),
    );
    drop(lists);
    if tx.send(Event::Library(rows, failed)).is_err() {
        return;
    }
    while let Ok(request) = requests.recv() {
        let (generation, index, id) = requests.try_iter().last().unwrap_or(request);
        let result = if let Some((owner, kind)) = id.split_once(':') {
            api.playlist(owner, kind).map(|(_, tracks)| tracks)
        } else {
            api.liked_tracks(&uid)
        };
        if tx.send(Event::Loaded(generation, index, result)).is_err() {
            break;
        }
    }
}

fn toggle_key(
    key: PhysicalKey,
    state: ElementState,
    repeat: bool,
    synthetic: bool,
    focused: bool,
) -> bool {
    key == PhysicalKey::Code(KeyCode::Space)
        && state == ElementState::Pressed
        && !repeat
        && !synthetic
        && focused
}

fn transport(cmd: Cmd, waiting: bool) -> Cmd {
    match cmd {
        Cmd::PlayPause if waiting => Cmd::Pause,
        other => other,
    }
}

pub fn run() -> Result<(), slint::PlatformError> {
    let cfg = config::Config::load();
    crate::api::set_lang(&cfg.lang);
    crate::api::ALLOW_EXPLICIT.store(cfg.allow_explicit, std::sync::atomic::Ordering::Relaxed);
    let path = config::dir().join("yaamp.json");
    let settings: Settings = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Settings {
            scale: default_scale(),
            skin: String::new(),
            volume: cfg.volume,
            source: "wave".into(),
        });
    let ui = AmpWindow::new()?;
    let drop_file = skins::setup(&ui, &settings);
    ui.set_brand(env!("MINI_NAME").to_uppercase().into());
    ui.set_level(settings.volume.clamp(0., 1.));
    let player = Player::start(Arc::new(|| {}), true);
    let samples = Arc::new(Mutex::new([0.; 512]));
    let _ = player.eq.monitor.set(samples.clone());
    player.send(Cmd::Volume(ui.get_level()));
    let mut api = cfg.token.map(|token| {
        let api = Api::new(&token);
        player.send(Cmd::Login(token));
        api
    });
    let (tx, rx) = mpsc::channel();
    let (request, requests) = mpsc::channel();
    let mut requests = Some(requests);
    let keyboard = tx.clone();
    ui.window().on_winit_window_event(move |window, event| {
        match event {
            WindowEvent::DroppedFile(path) => drop_file(path.clone()),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let focused = window.with_winit_window(|w| w.has_focus()).unwrap_or(false);
                if !toggle_key(
                    event.physical_key,
                    event.state,
                    event.repeat,
                    *is_synthetic,
                    focused,
                ) {
                    return EventResult::Propagate;
                }
                let _ = keyboard.send(Event::Command(Box::new(Cmd::PlayPause)));
            }
            _ => return EventResult::Propagate,
        }
        EventResult::PreventDefault
    });
    let media = tx.clone();
    mac::init_media_handler(move |cmd| {
        let _ = media.send(Event::Command(Box::new(cmd)));
    });
    let choose = tx.clone();
    ui.on_choose(move |i| {
        let _ = choose.send(Event::Select(i as usize));
    });
    let p = player.clone();
    let weak = ui.as_weak();
    ui.on_volume(move |v| {
        if let Some(ui) = weak.upgrade() {
            ui.set_level(v);
        }
        p.send(Cmd::Volume(v));
    });
    let p = player.clone();
    ui.on_seek(move |v| {
        p.seek(v * p.snapshot().duration);
    });
    let weak = ui.as_weak();
    let controls = tx.clone();
    ui.on_action(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let cmd = match name.as_str() {
            "drag" => {
                ui.window().with_winit_window(|w| {
                    let _ = w.drag_window();
                });
                return;
            }
            "close" => {
                let _ = ui.hide();
                return;
            }
            "min" => {
                ui.window().set_minimized(true);
                return;
            }
            "play" => Cmd::Resume,
            "pause" => Cmd::Pause,
            "stop" => {
                let _ = controls.send(Event::Command(Box::new(Cmd::Pause)));
                Cmd::Seek(0.)
            }
            "next" => Cmd::Next,
            "prev" => Cmd::Prev,
            "shuffle" => Cmd::Shuffle(!ui.get_mix()),
            "repeat" => Cmd::Repeat(match ui.get_repeat_mode() {
                0 => Repeat::All,
                1 => Repeat::One,
                _ => Repeat::Off,
            }),
            _ => return,
        };
        let _ = controls.send(Event::Command(Box::new(cmd)));
    });
    let mut rows = Vec::<Row>::new();
    let mut choice = Choice::default();
    let mut pending = false;
    let mut autoplay = false;
    let mut notice: Option<(&str, Instant)> = None;
    let mut dirty = None;
    let settings = std::rc::Rc::new(std::cell::RefCell::new(settings));
    let last = settings.clone();
    let bars = std::rc::Rc::new(slint::VecModel::from(vec![0; 20]));
    ui.set_bars(bars.clone().into());
    let mut last_info = None;
    let mut tick = 0u32;
    let weak = ui.as_weak();
    let on_exit = player.clone();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(55), move || {
        let Some(ui) = weak.upgrade() else { return };
        tick = tick.wrapping_add(1);
        if ui.get_playing() {
            let block = *samples.lock().unwrap();
            bars.set_vec(spectrum(&block).to_vec());
        }
        let first = rx.try_recv().ok();
        if first.is_none() && tick % 4 != 1 {
            return;
        }
        let s = player.snapshot();
        let mut settings = settings.borrow_mut();
        if s.status == Status::Ready {
            if let (Some(api), Some(requests)) = (api.take(), requests.take()) {
                let tx = tx.clone();
                let uid = s.uid.clone();
                thread::spawn(move || worker(api, uid, tx, requests));
            }
        }
        for event in first.into_iter().chain(rx.try_iter()) {
            match event {
                Event::Library(list, failed) => {
                    rows = list;
                    choice.active = restore(&rows, &settings.source);
                    ui.set_rows(ModelRc::from(
                        rows.iter()
                            .map(|r| r.title.as_str().into())
                            .collect::<Vec<slint::SharedString>>()
                            .as_slice(),
                    ));
                    if failed {
                        notice = Some(("Часть списков недоступна", Instant::now()));
                    }
                    if std::mem::take(&mut autoplay) {
                        let _ = tx.send(Event::Select(choice.active));
                    }
                }
                Event::Command(cmd) => match transport(*cmd, pending || autoplay) {
                    Cmd::Pause => {
                        autoplay = false;
                        choice.begin();
                        pending = false;
                        player.send(Cmd::Pause);
                    }
                    Cmd::Resume | Cmd::PlayPause if s.track.is_none() && !s.loading => {
                        if rows.is_empty() {
                            autoplay = true;
                        } else if !pending {
                            let _ = tx.send(Event::Select(choice.active));
                        }
                    }
                    Cmd::Next | Cmd::Prev if s.track.is_none() => {}
                    other => player.send(other),
                },
                Event::Select(i) => {
                    let Some(row) = rows.get(i) else { continue };
                    notice = None;
                    let generation = choice.begin();
                    pending = true;
                    if i == 0 {
                        let _ = tx.send(Event::Loaded(generation, i, Ok(vec![])));
                    } else {
                        let _ = request.send((generation, i, row.id.clone()));
                    }
                }
                Event::Loaded(generation, i, result) => {
                    if generation != choice.generation {
                        continue;
                    }
                    pending = false;
                    let Ok(tracks) = result else {
                        notice = Some(("Ошибка загрузки. Повторите выбор", Instant::now()));
                        continue;
                    };
                    if i != 0
                        && !tracks
                            .iter()
                            .any(|t| !t.explicit || crate::api::allow_explicit())
                    {
                        notice = Some(("Нет доступных треков", Instant::now()));
                        continue;
                    }
                    choice.complete(generation, i);
                    let row = &rows[i];
                    settings.source.clone_from(&row.id);
                    dirty = Some(Instant::now());
                    player.send(Cmd::Repeat(Repeat::Off));
                    if i == 0 {
                        player.send(Cmd::Shuffle(false));
                        player.send(Cmd::Wave(Source::Wave));
                    } else {
                        let source = Source::List {
                            kind: if i == 1 {
                                ListKind::Likes
                            } else {
                                ListKind::Playlist
                            },
                            id: row.id.clone(),
                            title: row.title.clone(),
                        };
                        player.send(Cmd::PlayList {
                            source,
                            tracks,
                            start: 0,
                            after: After::Stop,
                        });
                    }
                    player.send(Cmd::Resume);
                }
            }
        }
        if settings.update(&ui) {
            dirty = Some(Instant::now());
        }
        if dirty.is_some_and(|at| at.elapsed() > Duration::from_millis(350)) {
            save(&settings);
            dirty = None;
        }
        ui.set_active(choice.active as i32);
        ui.set_source(
            rows.get(choice.active)
                .map(|r| r.title.as_str())
                .unwrap_or("Яндекс Музыка")
                .into(),
        );
        let alert = notice
            .filter(|(_, at)| at.elapsed().as_secs() < 4)
            .map(|(msg, _)| msg)
            .or_else(|| {
                s.error
                    .as_ref()
                    .filter(|(_, at)| at.elapsed().as_secs() < 4)
                    .map(|(e, _)| e.as_str())
            });
        let message = match s.status {
            Status::LoggedOut => format!("Войдите в {}", env!("APP_NAME")),
            Status::Failed(_) => "Проверьте сеть и вход в аккаунт".into(),
            Status::Connecting => "Подключение…".into(),
            _ if pending || rows.is_empty() => "Загрузка…".into(),
            _ if alert.is_some() => alert.unwrap_or_default().to_owned(),
            _ => s
                .track
                .as_ref()
                .map(|t| format!("{} — {}", t.artists, t.title))
                .unwrap_or_else(|| {
                    if s.loading {
                        "Загрузка…".into()
                    } else {
                        ui.get_source().to_string()
                    }
                }),
        };
        if ui.get_song().as_str() != message {
            ui.set_glyphs(skins::glyphs(&message).as_slice().into());
            ui.set_song(message.into());
        }
        if !s.playing && ui.get_playing() {
            bars.set_vec(vec![0; 20]);
        }
        ui.set_playing(s.playing);
        ui.set_mix(s.shuffle);
        ui.set_repeat_mode(match s.repeat {
            Repeat::Off => 0,
            Repeat::All => 1,
            Repeat::One => 2,
        });
        let info = s.stream_info.filter(|_| s.track.is_some() && !s.loading);
        if info != last_info {
            last_info = info;
            let (kbps, hz, channels) = info.unwrap_or_default();
            ui.set_bitrate(if kbps > 0 {
                kbps.to_string().into()
            } else {
                Default::default()
            });
            ui.set_khz(if hz > 0 {
                (hz / 1000).to_string().into()
            } else {
                Default::default()
            });
            ui.set_channels(channels.into());
        }
        let secs = s.position as u32;
        let clock = format!("{:02}:{:02}", secs / 60, secs % 60);
        if ui.get_clock().as_str() != clock || ui.get_time_digits().row_count() == 0 {
            let digits = [secs / 600 % 10, secs / 60 % 10, secs / 10 % 6, secs % 10];
            ui.set_time_digits(digits.map(|n| n as i32).into());
            ui.set_clock(clock.into());
        }
        ui.set_progress((s.position / s.duration.max(1.)).clamp(0., 1.));
        mac::now_playing(s.track.as_ref(), s.playing, s.position, s.duration);
    });
    let result = ui.run();
    timer.stop();
    on_exit.leave();
    last.borrow_mut().update(&ui);
    save(&last.borrow());
    mac::now_playing(None, false, 0., 0.);
    result
}

impl Settings {
    fn update(&mut self, ui: &AmpWindow) -> bool {
        let name = ui.get_skin_name();
        if self.volume == ui.get_level()
            && self.scale == ui.get_zoom()
            && self.skin == name.as_str()
        {
            return false;
        }
        self.volume = ui.get_level();
        self.scale = ui.get_zoom();
        self.skin = name.to_string();
        true
    }
}

fn save(settings: &Settings) {
    let data = serde_json::to_vec(settings).unwrap();
    if let Err(e) = fs::write(config::dir().join("yaamp.json"), data) {
        config::log(format!("Не удалось сохранить настройки: {e}"));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_toggles_once_in_focused_window() {
        use ElementState::{Pressed, Released};
        let space = PhysicalKey::Code(KeyCode::Space);
        assert!(toggle_key(space, Pressed, false, false, true));
        assert!(!toggle_key(space, Released, false, false, true));
        assert!(!toggle_key(space, Pressed, true, false, true));
        assert!(!toggle_key(space, Pressed, false, true, true));
        assert!(!toggle_key(space, Pressed, false, false, false));
        assert!(!toggle_key(
            PhysicalKey::Code(KeyCode::Enter),
            Pressed,
            false,
            false,
            true
        ));
    }

    #[test]
    fn library_order_and_restore() {
        let rows = library(
            "7",
            [
                ("7", "3", "Лайки"),
                ("7", "9", "Оля"),
                ("7", "9", "Оля"),
                ("8", "9", "Другая"),
            ],
        );
        assert_eq!(
            rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["Моя волна", "Мне нравится", "Оля", "Другая"]
        );
        assert_eq!(restore(&rows, "7:9"), 2);
        assert_eq!(restore(&rows, "missing"), 0);
    }

    #[test]
    fn toggle_cancels_pending_playback() {
        assert!(matches!(transport(Cmd::PlayPause, true), Cmd::Pause));
        assert!(matches!(transport(Cmd::PlayPause, false), Cmd::PlayPause));
        assert!(matches!(transport(Cmd::Resume, true), Cmd::Resume));
    }

    #[test]
    fn latest_selection_wins() {
        let mut choice = Choice::default();
        let old = choice.begin();
        let new = choice.begin();
        assert!(!choice.complete(old, 2));
        assert_eq!(choice.active, 0);
        assert!(choice.complete(new, 1));
        assert_eq!(choice.active, 1);
    }

    #[test]
    fn tone_and_silence() {
        assert_eq!(spectrum(&[0.; 512]), [0; 20]);
        let tone = std::array::from_fn(|i| (i as f32 * std::f32::consts::TAU * 12. / 512.).sin());
        let levels = spectrum(&tone);
        assert!(levels[9] > 10 && levels[19] < 2);
    }
}
