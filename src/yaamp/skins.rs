//! Оформление Winamp Classic. В архиве читаем только известные ресурсы.
use image::{ImageFormat, ImageReader, RgbaImage};
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

const MAX_ARCHIVE: usize = 8 << 20;
const BAD: &str = "Не удалось прочитать шкурку";
const SHEETS: [(&str, u32, u32); 13] = [
    ("main", 275, 116),
    ("titlebar", 302, 14),
    ("cbuttons", 136, 36),
    ("numbers", 90, 13),
    ("playpaus", 27, 9),
    ("posbar", 306, 5),
    ("volume", 68, 418),
    ("shufrep", 92, 85),
    ("pledit", 276, 110),
    ("text", 150, 18),
    ("monoster", 56, 24),
    ("balance", 47, 420),
    ("nums_ex", 90, 13),
];

struct Theme {
    images: HashMap<String, RgbaImage>,
    colors: [u32; 4],
    bars: [u32; 16],
}
impl Theme {
    // Цвет текста на дисплее может не совпадать с цветом строк плейлиста.
    fn ink(&self) -> u32 {
        let Some(font) = self.images.get("text") else {
            return self.colors[0];
        };
        let bg = font.get_pixel(145, 0);
        let contrast =
            |p: &image::Rgba<u8>| (0..3).map(|i| u32::from(p[i].abs_diff(bg[i]))).sum::<u32>();
        let pixel = font
            .rows()
            .take(6)
            .flat_map(|row| row.take(130))
            .max_by_key(|p| contrast(p))
            .unwrap();
        if contrast(pixel) < 60 {
            return self.colors[0];
        }
        u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]])
    }
}

fn valid_name(name: &str) -> bool {
    !name.contains(['/', '\\'])
        && Path::new(name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wsz"))
}
fn read_bmp(data: &[u8], w: u32, h: u32) -> Option<RgbaImage> {
    let mut reader = ImageReader::with_format(Cursor::new(data), ImageFormat::Bmp);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(4 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    if img.width() < w || img.height() < h || img.width() > w + 128 || img.height() > h + 128 {
        return None;
    }
    Some(img.into_rgba8())
}
fn decode(data: &[u8]) -> Result<Theme, &'static str> {
    if data.len() > MAX_ARCHIVE {
        return Err(BAD);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| BAD)?;
    if zip.len() > 256 {
        return Err(BAD);
    }
    let mut theme = Theme {
        images: HashMap::new(),
        colors: [0x00ff00, 0xffffff, 0x000000, 0x0000c6],
        bars: std::array::from_fn(|i| {
            if i < 3 {
                0xff5420
            } else if i < 7 {
                0xffdc00
            } else {
                0x36ee20
            }
        }),
    };
    let mut budget = 16 << 20;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| BAD)?;
        let name = entry
            .name()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let sheet = name
            .strip_suffix(".bmp")
            .and_then(|key| SHEETS.iter().find(|s| s.0 == key));
        if sheet.is_none() && !matches!(name.as_str(), "pledit.txt" | "viscolor.txt") {
            continue;
        }
        let limit = budget.min(if sheet.is_some() { 2 << 20 } else { 65536 });
        let mut buf = vec![];
        entry
            .take(limit + 1)
            .read_to_end(&mut buf)
            .map_err(|_| BAD)?;
        if buf.len() as u64 > limit {
            return Err(BAD);
        }
        budget -= buf.len() as u64;
        if let Some(&(key, w, h)) = sheet {
            if let Some(img) = read_bmp(&buf, w, h) {
                theme.images.insert(key.to_owned(), img);
            }
        } else if name == "pledit.txt" {
            for line in String::from_utf8_lossy(&buf).lines() {
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let Some(i) = ["Normal", "Current", "NormalBG", "SelectedBG"]
                    .iter()
                    .position(|k| key.trim().eq_ignore_ascii_case(k))
                else {
                    continue;
                };
                if let Some(hex) = value.trim().trim_start_matches('#').get(..6) {
                    if let Ok(rgb) = u32::from_str_radix(hex, 16) {
                        theme.colors[i] = rgb;
                    }
                }
            }
        } else {
            let colors = String::from_utf8_lossy(&buf);
            let rgb = colors.lines().filter_map(|line| {
                let mut parts = line.split([',', ' ', '\t']).filter(|v| !v.is_empty());
                let mut next = || parts.next()?.parse::<u8>().ok();
                Some(u32::from_be_bytes([0, next()?, next()?, next()?]))
            });
            for (out, c) in theme.bars.iter_mut().zip(rgb.skip(2)) {
                *out = c;
            }
        }
    }
    if !theme.images.contains_key("main") {
        return Err("В архиве нет подходящего MAIN.BMP");
    }
    Ok(theme)
}

use crate::gui::AmpWindow;
use slint::{
    winit_030::{winit::event::WindowEvent, EventResult, WinitWindowAccessor},
    Color, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, SharedString,
};

pub(super) fn glyphs(text: &str) -> Vec<i32> {
    let mut codes = Vec::new();
    for ch in text.chars() {
        if codes.len() >= 256 {
            return vec![];
        }
        codes.push(match ch.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as i32 - 'A' as i32,
            c @ '0'..='9' => 31 + c as i32 - '0' as i32,
            ' ' => 29,
            '.' => 42,
            ':' => 43,
            '(' => 44,
            ')' => 45,
            '-' | '—' | '–' => 46,
            '!' => 48,
            '+' => 50,
            '/' => 52,
            _ => return vec![],
        });
    }
    codes
}

fn dir() -> PathBuf {
    crate::config::dir().join("YaAmp").join("skins")
}
fn installed() -> Vec<SharedString> {
    let mut names: Vec<_> = fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .map(SharedString::from)
        .collect();
    names.sort();
    names
}
fn load(path: &Path) -> Result<(Theme, String), &'static str> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| valid_name(n))
        .ok_or("Выберите файл .wsz")?;
    let file = fs::File::open(path).map_err(|_| BAD)?;
    if !file.metadata().map_err(|_| BAD)?.is_file() {
        return Err(BAD);
    }
    let mut data = vec![];
    file.take(MAX_ARCHIVE as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| BAD)?;
    let theme = decode(&data)?;
    let dest = dir().join(name);
    if path != dest {
        let save = || -> std::io::Result<()> {
            fs::create_dir_all(dir())?;
            let temp = dest.with_extension("wsz.tmp");
            fs::write(&temp, data)?;
            fs::rename(temp, dest)
        };
        save().map_err(|_| "Не удалось сохранить шкурку")?;
    }
    Ok((theme, name.into()))
}

fn apply(ui: &AmpWindow, theme: Option<&Theme>) {
    let image = |key: &str| -> Image {
        let Some(img) = theme.and_then(|t| t.images.get(key)) else {
            return Image::default();
        };
        Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            img.as_raw(),
            img.width(),
            img.height(),
        ))
    };
    ui.set_face(image("main"));
    ui.set_caption_strip(image("titlebar"));
    ui.set_transport(image("cbuttons"));
    ui.set_digits(if theme.is_some_and(|t| t.images.contains_key("numbers")) {
        image("numbers")
    } else {
        image("nums_ex")
    });
    ui.set_status_strip(image("playpaus"));
    ui.set_position_strip(image("posbar"));
    ui.set_volume_strip(image("volume"));
    ui.set_switches(image("shufrep"));
    ui.set_frame(image("pledit"));
    ui.set_stereo(image("monoster"));
    ui.set_balance(image("balance"));
    ui.set_letters(image("text"));
    if let Some(t) = theme {
        let color = |rgb| Color::from_argb_encoded(0xff000000 | rgb);
        ui.set_ink(color(t.ink()));
        ui.set_palette(t.colors.map(color).into());
        ui.set_spectrum(t.bars.map(color).into());
    }
}

pub(super) fn setup(ui: &AmpWindow, settings: &super::Settings) {
    ui.set_zoom(match settings.scale {
        100 | 200 => settings.scale,
        _ => 150,
    });
    ui.set_installed(installed().as_slice().into());
    let (tx, rx) = std::sync::mpsc::channel::<(i32, PathBuf)>();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let (generation, path) = rx.try_iter().last().unwrap_or(first);
            let result = load(&path);
            if weak
                .upgrade_in_event_loop(move |ui| {
                    if ui.get_generation() != generation {
                        return;
                    }
                    match result {
                        Ok((theme, name)) => {
                            apply(&ui, Some(&theme));
                            ui.set_skin_name(name.into());
                            ui.set_installed(installed().as_slice().into());
                        }
                        Err(msg) => {
                            if ui.get_face().size().width == 0 {
                                ui.set_skin_name(Default::default());
                            }
                            ui.invoke_warn(msg.into());
                        }
                    }
                })
                .is_err()
            {
                break;
            }
        }
    });
    let weak = ui.as_weak();
    let select = move |path: PathBuf| {
        let Some(ui) = weak.upgrade() else { return };
        let generation = ui.get_generation().wrapping_add(1);
        ui.set_generation(generation);
        if path.as_os_str().is_empty() {
            apply(&ui, None);
            ui.set_skin_name(Default::default());
        } else {
            let _ = tx.send((generation, path));
        }
    };
    if valid_name(&settings.skin) {
        ui.set_skin_name(settings.skin.as_str().into());
        select(dir().join(&settings.skin));
    }
    let drop_file = select.clone();
    ui.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::DroppedFile(path) = event {
            drop_file(path.clone());
            return EventResult::PreventDefault;
        }
        EventResult::Propagate
    });
    ui.on_select_skin(move |name| {
        if name.is_empty() {
            select(PathBuf::new());
        } else if valid_name(&name) {
            select(dir().join(name.as_str()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    fn archive(w: u32, h: u32) -> Vec<u8> {
        let mut bmp = Cursor::new(vec![]);
        image::RgbImage::new(w, h)
            .write_to(&mut bmp, image::ImageFormat::Bmp)
            .unwrap();
        let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
        for (name, data) in [
            ("Retro/MaIn.BMP", bmp.into_inner()),
            ("retro/PLEDIT.TXT", b"[Text]\r\nNormal=#ffcc00".to_vec()),
            (
                "retro/VISCOLOR.TXT",
                b"0,0,0\n0,0,0\n10,20,30 // top".to_vec(),
            ),
            ("retro/CBUTTONS.BMP", vec![1, 2]),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    #[test]
    fn nested_classic() {
        let skin = decode(&archive(275, 116)).unwrap();
        assert_eq!(skin.images["main"].dimensions(), (275, 116));
        assert!(!skin.images.contains_key("cbuttons"));
        assert_eq!(skin.colors[0], 0xffcc00);
        assert_eq!(skin.bars[0], 0x0a141e);
    }
    #[test]
    fn invalid_archives() {
        assert!(decode(b"no").is_err());
        assert!(decode(&archive(274, 116)).is_err());
        assert!(decode(&archive(275, 115)).is_err());
        assert!(decode(&archive(2049, 116)).is_err());
        assert!(decode(&vec![0; MAX_ARCHIVE + 1]).is_err());
    }
    #[test]
    fn display_ink_is_independent_of_playlist_colors() {
        let mut theme = decode(&archive(275, 116)).unwrap();
        let mut letters = RgbaImage::from_pixel(155, 18, image::Rgba([128, 0, 0, 255]));
        letters.put_pixel(1, 0, image::Rgba([255, 255, 255, 255]));
        theme.images.insert("text".into(), letters);
        assert_eq!(theme.ink(), 0xffffff);
        assert_eq!(theme.colors[0], 0xffcc00);
    }

    #[test]
    fn compact_controls() {
        for (name, width, height) in [("posbar", 306, 10), ("posbar", 307, 5), ("volume", 68, 419)]
        {
            let (_, w, h) = *SHEETS.iter().find(|s| s.0 == name).unwrap();
            let mut bmp = Cursor::new(vec![]);
            image::RgbImage::new(width, height)
                .write_to(&mut bmp, image::ImageFormat::Bmp)
                .unwrap();
            assert!(
                read_bmp(bmp.get_ref(), w, h).is_some(),
                "{name} {width}×{height}"
            );
        }
    }

    #[test]
    fn font_fallback() {
        assert_eq!(glyphs("Ab 09"), vec![0, 1, 29, 31, 40]);
        assert!(glyphs("Кино — Группа крови").is_empty());
    }

    #[test]
    fn old_settings() {
        let s: super::super::Settings =
            serde_json::from_str(r#"{"source":"likes","volume":0.2}"#).unwrap();
        assert_eq!(s.scale, 150);
        assert!(s.skin.is_empty());
        assert!(!valid_name("../escape.wsz"));
        assert!(valid_name("Blue.WSZ"));
    }
}
