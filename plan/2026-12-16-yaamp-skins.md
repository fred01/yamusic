# YaAmp Classic Implementation Plan

> **For agentic workers:** Use superpowers:executing-plans. Steps use checkbox syntax.

**Goal:** Загружать шкурки Winamp Classic без остановки музыки.

**Architecture:** Фоновое чтение архива, один активный набор спрайтов и общие команды YaAmp. Окно и плеер живут всё время работы.

**Tech Stack:** Rust 1.92, Slint, image BMP, ZIP Deflate.

**Spec:** plan/2026-12-16-yaamp-skins-design.md

## Global Constraints
macOS. Без извлечения путей ZIP, сторонних скинов в поставке и неограниченного кэша.

## Progress
- [x] src/yaamp/skins.rs, Cargo.toml — тесты BMP, палитры, ограничений и ZIP, затем загрузчик. Проверить cargo test --release skins.
- [x] src/yaamp.rs — проверить старый JSON, добавить выбор и масштаб, очередь импорта с проверкой поколения.
- [x] ui/yaamp.slint и ui/classic.slint — сетка Classic, переключение оформления и PL, контекстное меню. Проверить cargo clippy --release --all-targets -- -D warnings.
- [x] README.md, cargo test --release, cargo build --release, tools/make_app.sh --yaamp. Проверить на macOS и установить.

## Surprises & Discoveries
В реальных архивах встречаются POSBAR.BMP размером 306×10 и 307×5, а также VOLUME.BMP высотой 419 пикселей. В некоторых шкурках цвет плейлиста нечитабелен на дисплее трека.

## Decision Log
Принимать укороченные полосы перемотки, ограничивать область чтения размерами спрайта. Для кириллицы брать цвет из TEXT.BMP. Декодировать шкурки в одном фоновом потоке. Выбор оформления не меняет аудиопоток.

## Outcomes & Retrospective
Clippy и release-сборка прошли. 39 тестов прошли, 5 пропущены. На macOS проверены импорт десяти архивов, отрисовка Slint, переключение шкурок и PL в изолированном окне с тестовыми данными. Проверены подпись и установка. Перетаскивание из Finder и переключение при живом воспроизведении отдельно не проверялись.
