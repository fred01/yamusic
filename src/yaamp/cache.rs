//! Дневник «Моей волны» и копии аудио без перекодирования.
use crate::save::{audio_ext, file_name_max};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

const RECORDS: &str = ".yaamp.json";

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    pub time: String,
    pub id: String,
    pub title: String,
    pub ext: Option<String>,
}

impl Entry {
    fn name(&self) -> Option<String> {
        let ext = self.ext.as_deref()?;
        if !matches!(ext, "mp3" | "m4a" | "aac" | "flac") {
            return None;
        }
        let label = file_name_max(&self.title, 100);
        let mut label = label.as_str();
        while label.len() > 180 {
            label = &label[..label.char_indices().next_back()?.0];
        }
        Some(format!(
            "{} {} [{}].{ext}",
            self.time.replace(':', "-"),
            label.replace(['#', '%', '?'], "_"),
            self.id
        ))
    }

    fn valid(&self) -> bool {
        self.time.len() == 8
            && self.time.bytes().all(|c| c.is_ascii_digit() || c == b':')
            && !self.id.is_empty()
            && self.id.len() <= 32
            && self.id.bytes().all(|c| c.is_ascii_digit())
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn records(dir: &Path) -> io::Result<Vec<Entry>> {
    let file = match fs::File::open(dir.join(RECORDS)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let rows: Vec<Entry> = serde_json::from_reader(file.take(8 << 20))?;
    if !rows.iter().all(Entry::valid) {
        return Err(io::Error::other("повреждён список YaAmp"));
    }
    Ok(rows)
}

fn publish(dir: &Path, day: &str, rows: &[Entry]) -> io::Result<()> {
    let mut page = format!(
        r#"<!doctype html><html lang="ru"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Моя волна · {day}</title>
<style>body{{font:16px system-ui;background:#141414;color:#fafafa;max-width:52rem;margin:3rem auto;padding:0 1rem}}
h1,a{{color:#ffda00}}p{{padding:1rem 0;margin:0;border-bottom:1px solid #333}}
time{{font-variant-numeric:tabular-nums;color:#aaa;margin-right:1em}}a{{text-decoration:none}}a:hover{{text-decoration:underline}}
small a{{color:#bbb;margin-left:1em;white-space:nowrap}}</style>
<h1>Моя волна · {day}</h1>Нажмите на название, чтобы открыть трек в Яндекс Музыке."#
    );
    for row in rows {
        page.push_str(&format!(
            r#"<p><time>{}</time><a href="https://music.yandex.ru/track/{}">{}</a>"#,
            row.time,
            row.id,
            escape(&row.title)
        ));
        if let Some(name) = row.name() {
            page.push_str(&format!(
                r#"<small><a href="./{}">Слушать с диска</a></small>"#,
                escape(&name)
            ));
        }
        page.push_str("</p>\n");
    }
    page.push_str("</html>");
    for (name, data) in [(RECORDS, serde_json::to_vec(rows)?), ("index.html", page.into_bytes())] {
        let tmp = dir.join(format!(".yaamp-{}.tmp", std::process::id()));
        fs::File::create_new(&tmp)?.write_all(&data)?;
        fs::rename(tmp, dir.join(name))?;
    }
    Ok(())
}

fn is_day(day: &str) -> bool {
    day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn prune(root: &Path, limit: u64) -> io::Result<()> {
    let mut days = Vec::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        let day = item.file_name().to_string_lossy().into_owned();
        if is_day(&day) && item.file_type()?.is_dir() && item.path().join(RECORDS).is_file() {
            days.push(day);
        }
    }
    days.sort_unstable();
    let mut total = 0_u64;
    for day in days.into_iter().rev() {
        let dir = root.join(&day);
        let mut rows = records(&dir)?;
        let mut changed = false;
        for row in rows.iter_mut().rev() {
            let Some(name) = row.name() else { continue };
            let path = dir.join(name);
            match path.symlink_metadata() {
                Ok(m) if m.is_file() => {
                    total = total.saturating_add(m.len());
                    if total <= limit {
                        continue;
                    }
                    fs::remove_file(path)?;
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            row.ext = None;
            changed = true;
        }
        if changed {
            publish(&dir, &day, &rows)?;
        }
    }
    Ok(())
}

pub(super) fn store(root: &Path, day: &str, entry: Entry, mut source: impl Read, limit: u64) -> io::Result<()> {
    if !is_day(day) || !entry.valid() {
        return Err(io::Error::other("неверная дата или номер трека"));
    }
    let dir = root.join(day);
    fs::create_dir_all(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("ожидалась папка YaAmp"));
    }
    let mut rows = records(&dir)?;
    let i = if let Some(i) = rows.iter().position(|r| r.id == entry.id) {
        if rows[i].name().is_some_and(|name| dir.join(name).is_file()) {
            return Ok(());
        }
        i
    } else {
        if rows.is_empty() && dir.join("index.html").exists() {
            return Err(io::Error::other("в папке уже есть чужой index.html"));
        }
        rows.push(entry);
        publish(&dir, day, &rows)?;
        rows.len() - 1
    };
    let mut head = [0; 16];
    source.read_exact(&mut head)?;
    rows[i].ext = Some(audio_ext(&head).into());
    let path = dir.join(rows[i].name().unwrap());
    let tmp = dir.join(format!(".yaamp-{}.part", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(&head)?;
        let n = io::copy(&mut source.take(limit.saturating_sub(head.len() as u64) + 1), &mut file)?;
        if n + head.len() as u64 > limit {
            return Err(io::Error::other("трек больше кэша"));
        }
        file.flush()?;
        fs::hard_link(&tmp, path)
    })();
    fs::remove_file(tmp)?;
    result?;
    publish(&dir, day, &rows)?;
    prune(root, limit)
}
const AUDIO_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) struct WaveCache {
    tx: std::sync::mpsc::SyncSender<(String, Entry, crate::stream::Reader)>,
    queued: Option<u64>,
}

impl WaveCache {
    pub fn start() -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(String, Entry, crate::stream::Reader)>(8);
        let root = crate::sys::music_dir().join("YaAMP/Cache");
        std::thread::Builder::new()
            .name("yaamp-cache".into())
            .spawn(move || {
                for (day, entry, reader) in rx {
                    if let Err(e) = store(&root, &day, entry, reader, AUDIO_LIMIT) {
                        crate::config::log(format!("Кэш волны: {e}"));
                    }
                }
            })
            .map_err(|e| crate::config::log(format!("Запуск кэша волны: {e}")))
            .ok()?;
        Some(Self { tx, queued: None })
    }

    pub fn playing(&mut self, generation: u64, track: &crate::api::Track, buf: &std::sync::Arc<crate::stream::Buf>) {
        if self.queued == Some(generation) {
            return;
        }
        let now = chrono::Local::now();
        let mut title = format!("{} — {}", track.artists, track.title);
        if !track.version.is_empty() {
            title.push_str(&format!(" ({})", track.version));
        }
        let entry = Entry {
            time: now.format("%H:%M:%S").to_string(),
            id: track.id.clone(),
            title,
            ext: None,
        };
        // Читатель удерживает временный файл и загрузку после переключения трека.
        if self
            .tx
            .try_send((now.date_naive().to_string(), entry, buf.reader()))
            .is_ok()
        {
            self.queued = Some(generation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "2026-12-17";
    const MP3: &[u8] = b"ID3------------------";
    const MP4: &[u8] = b"0000ftyp-------------";

    fn entry(id: &str) -> Entry {
        Entry {
            id: id.into(),
            time: "09:12:48".into(),
            title: "A & B — <live>/#?".into(),
            ext: None,
        }
    }

    fn check(name: &str, f: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!(
            "yaamp-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        fs::create_dir(&dir).unwrap();
        f(&dir);
        fs::remove_dir_all(dir).unwrap();
    }

    fn files(root: &Path, ext: &str) -> Vec<std::path::PathBuf> {
        fs::read_dir(root.join(DAY))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == ext))
            .collect()
    }

    #[test]
    fn preserves_bytes_and_deduplicates_tracks_by_id() {
        check("day", |dir| {
            store(dir, DAY, entry("7"), MP3, 1024).unwrap();
            store(dir, DAY, entry("7"), MP4, 1024).unwrap();
            store(dir, DAY, entry("8"), MP4, 1024).unwrap();
            assert_eq!(fs::read(&files(dir, "mp3")[0]).unwrap(), MP3);
            assert_eq!(fs::read(&files(dir, "m4a")[0]).unwrap(), MP4);
            assert_eq!(files(dir, "m4a").len(), 1);
            let page = fs::read_to_string(dir.join(DAY).join("index.html")).unwrap();
            assert_eq!(page.matches("https://music.yandex.ru/track/7").count(), 1);
            assert!(page.contains("09:12:48") && page.contains("&lt;live&gt;") && !page.contains("<live>"));
        });
    }

    #[test]
    fn incomplete_audio_leaves_a_link_and_can_be_retried() {
        check("retry", |dir| {
            let broken = MP3.chain(io::repeat(0).take(100));
            assert!(store(dir, DAY, entry("8"), broken, 50).is_err());
            assert!(files(dir, "mp3").is_empty() && files(dir, "part").is_empty());
            assert!(fs::read_to_string(dir.join(DAY).join("index.html"))
                .unwrap()
                .contains("/track/8"));
            store(dir, DAY, entry("8"), MP3, 50).unwrap();
            assert_eq!(files(dir, "mp3").len(), 1);
        });
    }

    #[test]
    fn cleans_only_older_managed_audio_across_days() {
        check("limit", |dir| {
            store(dir, DAY, entry("7"), MP3, 30).unwrap();
            let old = files(dir, "mp3").pop().unwrap();
            let own = dir.join(DAY).join("не удалять.mp3");
            fs::write(&own, MP3).unwrap();
            store(dir, "2026-12-18", entry("7"), MP4, 30).unwrap();
            assert!(!old.exists() && own.exists());
            assert!(fs::read_to_string(dir.join(DAY).join("index.html"))
                .unwrap()
                .contains("/track/7"));
            assert!(fs::read_dir(dir.join("2026-12-18"))
                .unwrap()
                .flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "m4a")));
        });
    }
}
