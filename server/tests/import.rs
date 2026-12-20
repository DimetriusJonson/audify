//! Importer integration tests: generated WAV fixtures, dedupe, fallback names.

use std::io::Write;
use std::path::Path;

use server::config::AppPaths;
use server::db;
use server::importer::ImportManager;

/// Writes a tiny valid WAV file (PCM, 8-bit mono, `seconds` of silence).
fn write_wav(path: &Path, seconds: u32) {
    let sample_rate: u32 = 8000;
    let data_len = sample_rate * seconds;
    let mut file = std::fs::File::create(path).unwrap();

    let mut header = Vec::new();
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_len).to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes()); // PCM
    header.extend_from_slice(&1u16.to_le_bytes()); // mono
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&8u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());
    file.write_all(&header).unwrap();
    file.write_all(&vec![128u8; data_len as usize]).unwrap();
}

fn temp_paths(tag: &str) -> AppPaths {
    let dir = std::env::temp_dir().join(format!(
        "audify-import-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    AppPaths::build(dir)
}

async fn run_import(paths: &AppPaths, source: &Path) -> server::models::ImportJob {
    let pool = db::create_pool(paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let manager = ImportManager::new(pool.clone(), paths.clone(), analysis, identification);
    let job = manager.start(&source.display().to_string()).await.unwrap();

    // Poll until the job finishes (the importer runs on a spawned task).
    for _ in 0..200 {
        let job = server::repo::imports::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            return job;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("import did not finish in time");
}

#[tokio::test]
async fn imports_wav_files_with_fallback_names() {
    let paths = temp_paths("basic");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(source.join("nested")).unwrap();
    write_wav(&source.join("song.wav"), 1);
    write_wav(&source.join("nested").join("other.wav"), 2);
    write_wav(&source.join("ignored.txt"), 1);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.total, 2);
    assert_eq!(job.imported, 2);
    assert_eq!(job.failed, 0);

    let pool = db::create_pool(&paths).await.unwrap();
    let tracks = server::repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 2);

    // Fallback names: unknown artist, "Синглы" album, title = file stem.
    let song = tracks.tracks.iter().find(|t| t.title == "song").unwrap();
    assert_eq!(song.artist_name, "Неизвестный артист");
    assert_eq!(song.album_title.as_deref(), Some("Синглы"));

    // The media was copied into the library, mirroring the source layout
    // including the import root folder name.
    assert!(paths.media_dir().join("source").join("song.wav").is_file());
    assert!(paths.media_dir().join("source").join("nested").join("other.wav").is_file());
}

/// Структура папок источника воспроизводится внутри `media/` вместе с именем
/// корня импорта: `/…/source/Rock/…` → `media/source/Rock/…`.
#[tokio::test]
async fn import_preserves_source_folder_structure() {
    let paths = temp_paths("structure");
    let source = paths.data_dir.join("source");
    let deep = source.join("Rock").join("1991 - Album").join("CD1");
    std::fs::create_dir_all(&deep).unwrap();
    write_wav(&deep.join("01 - song.wav"), 1);
    write_wav(&source.join("single.wav"), 2);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 2);

    // Зеркало: файлы легли туда же, где в источнике, включая имя корня.
    let mirrored = paths.media_dir().join("source").join("Rock").join("1991 - Album").join("CD1");
    assert!(paths.media_dir().join("source").join("single.wav").is_file());
    assert!(mirrored.join("01 - song.wav").is_file());

    // В БД путь относительный и сохраняет вложенность.
    let pool = db::create_pool(&paths).await.unwrap();
    let track: (String,) = sqlx::query_as("SELECT path FROM tracks WHERE title = '01 - song'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(track.0, "media/source/Rock/1991 - Album/CD1/01 - song.wav");
    assert!(paths.data_dir.join(&track.0).is_file());
}

/// Если папка в `media/` занята не-каталогом (файлом с тем же именем), имени
/// добавляется счётчик: `Legenda_2`, `Legenda_3`, … Занятые нумерованные
/// варианты пропускаются, уже созданная нумерованная папка переиспользуется.
#[tokio::test]
async fn occupied_folder_gets_a_numbered_name() {
    let paths = temp_paths("occupied");
    let source = paths.data_dir.join("source");
    let album = source.join("Legenda");
    std::fs::create_dir_all(&album).unwrap();
    write_wav(&album.join("01 - song.wav"), 1);
    write_wav(&album.join("02 - song.wav"), 2);

    // В зеркале `media/source` `Legenda` и `Legenda_2` заняты файлами —
    // свободным становится `Legenda_3`.
    let media_album = paths.media_dir().join("source");
    std::fs::create_dir_all(&media_album).unwrap();
    std::fs::write(media_album.join("Legenda"), b"x").unwrap();
    std::fs::write(media_album.join("Legenda_2"), b"x").unwrap();

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 2);

    // Оба файла легли в `Legenda_3`: счётчик не растёт на каждом файле.
    assert!(media_album.join("Legenda_3").join("01 - song.wav").is_file());
    assert!(media_album.join("Legenda_3").join("02 - song.wav").is_file());

    let pool = db::create_pool(&paths).await.unwrap();
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT path FROM tracks ORDER BY title").fetch_all(&pool).await.unwrap();
    let paths_in_db: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        paths_in_db,
        vec!["media/source/Legenda_3/01 - song.wav", "media/source/Legenda_3/02 - song.wav"]
    );
}

/// Существующая папка в `media/` не плодит нумерованные копии: повторный импорт
/// доливает новые файлы в неё, старые (по хэшу) пропускаются.
#[tokio::test]
async fn existing_folder_is_reused_not_renamed() {
    let paths = temp_paths("reuse");
    let source = paths.data_dir.join("source");
    let album = source.join("Legenda");
    std::fs::create_dir_all(&album).unwrap();
    write_wav(&album.join("01 - song.wav"), 1);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    // Вторая партия файлов в ту же папку источника: цель — та же
    // `media/source/Legenda`.
    write_wav(&album.join("02 - song.wav"), 2);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);
    assert_eq!(job.skipped, 1);

    let media = paths.media_dir().join("source");
    assert!(media.join("Legenda").join("01 - song.wav").is_file());
    assert!(media.join("Legenda").join("02 - song.wav").is_file());
    assert!(!media.join("Legenda_2").exists(), "нумерованная копия не нужна");
}

#[tokio::test]
async fn duplicate_files_are_skipped() {
    let paths = temp_paths("dedupe");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    write_wav(&source.join("a.wav"), 1);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    // Same content under a different name: same BLAKE3 hash → both files skipped.
    write_wav(&source.join("b.wav"), 1);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.skipped, 2);
    assert_eq!(job.imported, 0);

    let pool = db::create_pool(&paths).await.unwrap();
    let tracks = server::repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 1);
}

#[tokio::test]
async fn scan_filters_hidden_dirs_and_extensions() {
    let paths = temp_paths("scan");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(source.join(".hidden")).unwrap();
    std::fs::create_dir_all(source.join("$RECYCLE.BIN")).unwrap();
    write_wav(&source.join("ok.wav"), 1);
    write_wav(&source.join(".hidden").join("secret.wav"), 1);
    write_wav(&source.join("$RECYCLE.BIN").join("junk.wav"), 1);
    std::fs::write(source.join("readme.txt"), b"x").unwrap();
    write_png(&source.join("cover.png"), 100, 100);
    write_png(&source.join(".hidden").join("cover.png"), 100, 100);

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let scan = server::importer::scan::scan_tree(&source, &cancel).unwrap();
    assert_eq!(scan.audio.len(), 1);
    assert!(scan.audio[0].path.ends_with("ok.wav"));

    // Sidecar images are grouped by folder; hidden folders stay skipped.
    assert_eq!(scan.images.get(&source).map(Vec::len), Some(1));
    assert!(!scan.images.contains_key(&source.join(".hidden")));
}

/// Writes a WAV carrying an ID3v2.3 "id3 " chunk with an album tag — the way rips
/// often store tags inside WAV files, and what lofty reads back.
fn write_wav_with_album(path: &Path, album: &str) {
    let sample_rate: u32 = 8000;
    let data_len = sample_rate; // one second of silence

    // One TALB frame (album), encoding 0 = ISO-8859-1.
    let text = album.as_bytes();
    let mut frames = Vec::new();
    frames.extend_from_slice(b"TALB");
    frames.extend_from_slice(&(text.len() as u32 + 3).to_be_bytes()); // size + flags + encoding
    frames.extend_from_slice(&[0u8; 2]); // flags
    frames.push(0u8); // ISO-8859-1
    frames.extend_from_slice(text);

    // ID3v2 header with a synchsafe size of the frame section.
    let synchsafe = |n: usize| -> [u8; 4] {
        [
            ((n >> 21) & 0x7f) as u8,
            ((n >> 14) & 0x7f) as u8,
            ((n >> 7) & 0x7f) as u8,
            (n & 0x7f) as u8,
        ]
    };
    let mut id3 = Vec::new();
    id3.extend_from_slice(b"ID3");
    id3.extend_from_slice(&[3, 0]); // v2.3.0
    id3.extend_from_slice(&[0u8]); // flags
    id3.extend_from_slice(&synchsafe(frames.len()));
    id3.extend_from_slice(&frames);
    if id3.len() % 2 == 1 {
        id3.push(0); // RIFF chunks are padded to an even size.
    }

    let riff_size = 4 + (8 + id3.len()) + (8 + 16) + (8 + data_len as usize);
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(riff_size as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"id3 ");
    out.extend_from_slice(&(id3.len() as u32).to_le_bytes());
    out.extend_from_slice(&id3);
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // block align
    out.extend_from_slice(&8u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&vec![128u8; data_len as usize]);

    std::fs::write(path, out).unwrap();
}

/// WAV с одной ID3v2.3-рамкой APIC (встроенная картинка трека) — как у
/// реальных файлов с album art.
fn write_wav_with_picture(path: &Path, picture: &[u8]) {
    let sample_rate: u32 = 8000;
    let data_len = sample_rate; // one second of silence

    // APIC v2.3 payload: encoding(0 = ISO-8859-1) + MIME\0 + picture type +
    // description\0 + binary data.
    let mut payload = Vec::new();
    payload.push(0u8);
    payload.extend_from_slice(b"image/png");
    payload.push(0u8);
    payload.push(3u8); // front cover
    payload.push(0u8); // пустое описание
    payload.extend_from_slice(picture);

    let mut frames = Vec::new();
    frames.extend_from_slice(b"APIC");
    frames.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frames.extend_from_slice(&[0u8; 2]); // flags
    frames.extend_from_slice(&payload);

    // ID3v2 header with a synchsafe size of the frame section.
    let synchsafe = |n: usize| -> [u8; 4] {
        [
            ((n >> 21) & 0x7f) as u8,
            ((n >> 14) & 0x7f) as u8,
            ((n >> 7) & 0x7f) as u8,
            (n & 0x7f) as u8,
        ]
    };
    let mut id3 = Vec::new();
    id3.extend_from_slice(b"ID3");
    id3.extend_from_slice(&[3, 0]); // v2.3.0
    id3.extend_from_slice(&[0u8]); // flags
    id3.extend_from_slice(synchsafe(frames.len()).as_slice());
    id3.extend_from_slice(&frames);
    if id3.len() % 2 == 1 {
        id3.push(0); // RIFF chunks are padded to an even size.
    }

    let riff_size = 4 + (8 + id3.len()) + (8 + 16) + (8 + data_len as usize);
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(riff_size as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"id3 ");
    out.extend_from_slice(&(id3.len() as u32).to_le_bytes());
    out.extend_from_slice(&id3);
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // block align
    out.extend_from_slice(&8u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(&vec![128u8; data_len as usize]);

    std::fs::write(path, out).unwrap();
}

/// Minimal PNG: signature + IHDR with the given dimensions. The importer only probes
/// headers for the square check, it never decodes the pixels.
fn write_png(path: &Path, width: u32, height: u32) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn folder_images_become_album_cover_with_front_priority() {
    let paths = temp_paths("cover-front");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("My Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "My Album");

    // None of the images is square; `front` still wins by name.
    write_png(&album_dir.join("a_back.png"), 800, 400);
    write_png(&album_dir.join("fRONT.png"), 900, 300);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let cover = cover.0.expect("album has a cover");
    assert!(cover.starts_with("covers/albums/"));

    let stored = std::fs::read(paths.data_dir.join(&cover)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("fRONT.png")).unwrap());

    // Every image of the folder is in the gallery, the cover among them.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    let gallery: Vec<&str> = detail.images.iter().map(|img| img.path.as_str()).collect();
    assert_eq!(gallery.len(), 2);
    assert!(gallery.contains(&cover.as_str()));
    assert!(detail.images.iter().all(|img| img.album_id == album_id.0));
}

#[tokio::test]
async fn folder_images_fall_back_to_square_then_order() {
    let paths = temp_paths("cover-square");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("Other Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("song.wav"), "Other Album");

    // No front: the square image beats the one that comes first in order.
    write_png(&album_dir.join("a_wide.png"), 800, 400);
    write_png(&album_dir.join("z_square.png"), 500, 500);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let stored = std::fs::read(paths.data_dir.join(cover.0.unwrap())).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("z_square.png")).unwrap());

    // Both images are in the gallery.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.images.len(), 2);
}

#[tokio::test]
async fn prefixed_tag_and_year_prefixed_folder_share_images() {
    let paths = temp_paths("cover-year-prefix");
    let source = paths.data_dir.join("source");
    // The real-world case: the tag carries an "Artist - Album" prefix while the
    // folder adds a year in front of it.
    let album_dir = source.join("1993 - Enigma 2 - The Cross Of Changes");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Enigma 2 - The Cross Of Changes");
    write_png(&album_dir.join("Back.png"), 800, 400);
    write_png(&album_dir.join("Front.png"), 600, 600);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let cover = cover.0.expect("album has a cover");
    let stored = std::fs::read(paths.data_dir.join(&cover)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("Front.png")).unwrap());

    // Both folder images are in the gallery.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.images.len(), 2);
}

#[tokio::test]
async fn disc_folder_without_images_falls_back_to_parent_folder() {
    let paths = temp_paths("cover-parent");
    let source = paths.data_dir.join("source");
    // A multi-disc edition keeps its artwork in the root; the disc folders hold
    // only the tracks.
    let edition = source.join("2006 - A Posteriori (Special Edition 2CD)");
    let disc = edition.join("CD1 - A Posteriori");
    std::fs::create_dir_all(&disc).unwrap();
    write_wav_with_album(&disc.join("01 - song.wav"), "A Posteriori (CD1)");
    write_png(&edition.join("Back.png"), 800, 400);
    write_png(&edition.join("Front.png"), 600, 600);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let cover = cover.0.expect("album has a cover");
    let stored = std::fs::read(paths.data_dir.join(&cover)).unwrap();
    assert_eq!(stored, std::fs::read(edition.join("Front.png")).unwrap());

    // Every image of the edition root is in the gallery.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.images.len(), 2);
}

#[tokio::test]
async fn own_folder_images_win_over_the_parent_folder() {
    let paths = temp_paths("cover-own-first");
    let source = paths.data_dir.join("source");
    let edition = source.join("My Edition (2CD)");
    let disc = edition.join("CD1 - My Album");
    std::fs::create_dir_all(&disc).unwrap();
    write_wav_with_album(&disc.join("01 - song.wav"), "My Album (CD1)");
    write_png(&edition.join("Front.png"), 600, 600);
    // The disc folder carries its own (matching) artwork: it wins over the root.
    write_png(&disc.join("Back.png"), 800, 400);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let stored = std::fs::read(paths.data_dir.join(cover.0.unwrap())).unwrap();
    assert_eq!(stored, std::fs::read(disc.join("Back.png")).unwrap());

    // Only the disc folder's image is in the gallery, not the edition root's.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.images.len(), 1);
}

#[tokio::test]
async fn images_in_sibling_subfolders_become_the_album_cover() {
    let paths = temp_paths("cover-sibling");
    let source = paths.data_dir.join("source");
    // `2000 - Himmelfahrt/Covers/Front.png` sits next to the tracks themselves —
    // the album folder name matches, so the sibling folder's images are used.
    let album_dir = source.join("2000 - Himmelfahrt");
    std::fs::create_dir_all(album_dir.join("Covers")).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Himmelfahrt");
    write_png(&album_dir.join("Covers/Front.png"), 600, 600);
    write_png(&album_dir.join("Covers/Back.png"), 800, 400);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let cover = cover.0.expect("album has a cover");
    let stored = std::fs::read(paths.data_dir.join(&cover)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("Covers/Front.png")).unwrap());

    // Both sibling-folder images are in the gallery.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.images.len(), 2);
}

#[tokio::test]
async fn sibling_folder_images_are_used_without_a_matching_folder_name() {
    let paths = temp_paths("cover-sibling-unrelated");
    let source = paths.data_dir.join("source");
    // The album folder itself carries no images; only its `Covers` subfolder does.
    let album_dir = source.join("Random Stuff");
    std::fs::create_dir_all(album_dir.join("Covers")).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "My Album");
    write_png(&album_dir.join("Covers/Art.png"), 600, 600);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    let cover = cover.0.expect("album has a cover");
    let stored = std::fs::read(paths.data_dir.join(&cover)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("Covers/Art.png")).unwrap());
}

#[tokio::test]
async fn unrelated_folder_name_ignores_images() {
    let paths = temp_paths("cover-unrelated");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("Random Stuff");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("song.wav"), "My Album");
    write_png(&album_dir.join("front.png"), 500, 500);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let cover: (Option<String>,) =
        sqlx::query_as("SELECT cover_path FROM albums").fetch_one(&pool).await.unwrap();
    assert_eq!(cover.0, None);

    // Unrelated folder: nothing enters the gallery either.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert!(detail.images.is_empty());
}

#[tokio::test]
async fn start_rejects_missing_folder() {
    let paths = temp_paths("missing");
    let pool = db::create_pool(&paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let manager = ImportManager::new(pool, paths.clone(), analysis, identification);
    let missing = paths.data_dir.join("nope");
    let err = manager.start(&missing.display().to_string()).await.unwrap_err();
    assert!(matches!(err, server::error::AppError::InvalidInput(_)));
}

/// A real, decodable PNG (the `write_png` stubs above carry a header only).
fn write_real_png(path: &Path, width: u32, height: u32) {
    use image::{DynamicImage, ImageBuffer, Rgba};
    let img = ImageBuffer::from_fn(width, height, |x, y| {
        Rgba([(x % 256) as u8, (y % 256) as u8, 64, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
    std::fs::write(path, out.into_inner()).unwrap();
}

#[tokio::test]
async fn import_stores_a_downscaled_cover_preview() {
    let paths = temp_paths("cover-preview");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("Preview Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Preview Album");
    write_real_png(&album_dir.join("front.png"), 640, 480);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT cover_path, cover_preview_path FROM albums")
            .fetch_one(&pool)
            .await
            .unwrap();
    let cover = row.0.expect("альбом получает обложку");
    let preview = row.1.expect("обложка получает превью");
    assert!(cover.starts_with("covers/albums/"));
    assert!(preview.starts_with("covers/albums/previews/"));
    assert!(preview.ends_with(".jpg"));

    // The preview exists on disk and is downscaled to at most 320px per side.
    let bytes = std::fs::read(paths.data_dir.join(&preview)).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    assert_eq!(img.width(), 320);
    assert_eq!(img.height(), 240);

    // The read model exposes both paths.
    let album_id: (i64,) = sqlx::query_as("SELECT id FROM albums").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_album(&pool, album_id.0).await.unwrap();
    assert_eq!(detail.album.cover_path.as_deref(), Some(cover.as_str()));
    assert_eq!(detail.album.cover_preview_path.as_deref(), Some(preview.as_str()));

    // Every gallery image carries its own preview (the slider serves it, the
    // lightbox loads the original on demand).
    let gallery: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT path, preview_path FROM album_images")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(gallery.len(), 1);
    let (image_rel, image_preview) = &gallery[0];
    let image_preview = image_preview.as_deref().expect("галерейное изображение получает превью");
    assert!(std::fs::exists(paths.data_dir.join(image_rel)).unwrap());
    let preview_bytes = std::fs::read(paths.data_dir.join(image_preview)).unwrap();
    let img = image::load_from_memory(&preview_bytes).unwrap();
    assert_eq!(img.width(), 320);
    assert_eq!(img.height(), 240);
    assert_eq!(detail.images[0].preview_path.as_deref(), Some(image_preview));
}

#[tokio::test]
async fn import_stores_the_tracks_own_cover() {
    let paths = temp_paths("track-cover");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    let png_path = source.join("art.png");
    write_real_png(&png_path, 640, 480);
    let picture = std::fs::read(&png_path).unwrap();
    write_wav_with_picture(&source.join("01 - song.wav"), &picture);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT cover_path, cover_preview_path FROM tracks")
            .fetch_one(&pool)
            .await
            .unwrap();
    let cover = row.0.expect("трек получает собственную обложку");
    let preview = row.1.expect("обложка трека получает превью");
    assert!(cover.starts_with("covers/tracks/"));
    assert!(cover.ends_with(".png"));
    assert!(preview.starts_with("covers/tracks/previews/"));
    assert!(preview.ends_with(".jpg"));
    // Content-addressed: имя файла — blake3-хэш байтов картинки.
    let hash = blake3::hash(&picture).to_hex().to_string();
    assert!(cover.starts_with(&format!("covers/tracks/{hash}")));

    // Файсы на диске; превью уменьшено до 320px.
    assert!(std::fs::exists(paths.data_dir.join(&cover)).unwrap());
    let bytes = std::fs::read(paths.data_dir.join(&preview)).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    assert_eq!(img.width(), 320);

    // Read model отдаёт cover_path как cache-busting ключ.
    let page = server::repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(page.tracks[0].cover_key.as_deref(), Some(cover.as_str()));
}

#[tokio::test]
async fn gallery_previews_are_generated_for_every_sidecar_image() {
    let paths = temp_paths("gallery-preview");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("Gallery Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Gallery Album");
    write_real_png(&album_dir.join("front.png"), 640, 480);
    write_real_png(&album_dir.join("back.png"), 300, 300);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT path, preview_path FROM album_images ORDER BY position")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 2);
    for (rel, preview) in &rows {
        let preview = preview.as_deref().expect("у каждого изображения галереи есть превью");
        assert!(preview.starts_with("covers/albums/previews/"));
        assert!(preview.ends_with(".jpg"));
        let bytes = std::fs::read(paths.data_dir.join(preview)).unwrap();
        let img = image::load_from_memory(&bytes).unwrap();
        // No upscaling: a 300×300 image keeps its size.
        assert!(img.width() <= 320 && img.height() <= 320);
        if rel.ends_with("back.png") {
            assert_eq!((img.width(), img.height()), (300, 300));
        }
    }
}

#[tokio::test]
async fn import_survives_an_undecodable_cover() {
    let paths = temp_paths("cover-broken");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("Broken Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Broken Album");
    // The header-only stub decodes to nothing: the preview must not be fatal.
    write_png(&album_dir.join("front.png"), 100, 100);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT cover_path, cover_preview_path FROM albums")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(row.0.is_some(), "оригинал всё равно сохранён");
    assert!(row.1.is_none(), "сбой превью не ломает импорт");
}

/// Обложка артиста выводится из обложки его первого альбома: физическая копия
/// под `covers/artists/` (артист переживёт удаление альбома) + своё превью.
#[tokio::test]
async fn artist_gets_cover_from_first_album() {
    let paths = temp_paths("artist-cover-adopt");
    let source = paths.data_dir.join("source");
    let album_dir = source.join("First Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "First Album");
    write_real_png(&album_dir.join("front.png"), 640, 480);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists")
            .fetch_one(&pool)
            .await
            .unwrap();
    let image = row.0.expect("артист получает обложку первого альбома");
    let preview = row.1.expect("обложка артиста получает превью");
    assert!(image.starts_with("covers/artists/"));
    assert!(preview.starts_with("covers/artists/previews/"));
    assert!(preview.ends_with(".jpg"));

    // Копия физическая и независимая: байты те же, файл живёт отдельно от альбома.
    let stored = std::fs::read(paths.data_dir.join(&image)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("front.png")).unwrap());

    let bytes = std::fs::read(paths.data_dir.join(&preview)).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    assert_eq!((img.width(), img.height()), (320, 240));

    // Read-модель отдаёт обе колонки.
    let artist_id: (i64,) =
        sqlx::query_as("SELECT id FROM artists").fetch_one(&pool).await.unwrap();
    let detail = server::repo::library::get_artist(&pool, artist_id.0).await.unwrap();
    assert_eq!(detail.artist.image_path.as_deref(), Some(image.as_str()));
    assert_eq!(detail.artist.image_preview_path.as_deref(), Some(preview.as_str()));
}

/// Артист, созданный импортом без обложки, получает её, когда следующий импорт
/// приносит обложку альбома.
#[tokio::test]
async fn artist_gets_cover_when_a_later_import_brings_one() {
    let paths = temp_paths("artist-cover-later");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();

    // Первый проход: трек без обложки → артист создаётся без изображения.
    write_wav(&source.join("single.wav"), 1);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let before: (Option<String>,) =
        sqlx::query_as("SELECT image_path FROM artists").fetch_one(&pool).await.unwrap();
    assert_eq!(before.0, None, "без обложки у альбома обложки нет и у артиста");

    // Второй проход: альбом с обложкой для того же артиста.
    let album_dir = source.join("Later Album");
    std::fs::create_dir_all(&album_dir).unwrap();
    write_wav_with_album(&album_dir.join("01 - song.wav"), "Later Album");
    write_real_png(&album_dir.join("front.png"), 500, 500);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT image_path, image_preview_path FROM artists")
            .fetch_one(&pool)
            .await
            .unwrap();
    let image = row.0.expect("артист получает обложку при следующем импорте");
    assert!(row.1.is_some());
    let stored = std::fs::read(paths.data_dir.join(&image)).unwrap();
    assert_eq!(stored, std::fs::read(album_dir.join("front.png")).unwrap());
}

/// Обложка, установленная артисту ранее, не перезаписывается последующими
/// импортами: артист оставляет обложку первого альбома.
#[tokio::test]
async fn existing_artist_cover_is_not_overwritten() {
    let paths = temp_paths("artist-cover-keep");
    let source = paths.data_dir.join("source");

    // Альбом один: артист получает его обложку.
    let album_one = source.join("Album One");
    std::fs::create_dir_all(&album_one).unwrap();
    write_wav_with_album(&album_one.join("01 - song.wav"), "Album One");
    write_real_png(&album_one.join("front.png"), 600, 600);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let pool = db::create_pool(&paths).await.unwrap();
    let first: (Option<String>,) =
        sqlx::query_as("SELECT image_path FROM artists").fetch_one(&pool).await.unwrap();
    let first = first.0.expect("первый альбом дал артисту обложку");

    // Альбом два с другой обложкой: путь артиста не меняется.
    let album_two = source.join("Album Two");
    std::fs::create_dir_all(&album_two).unwrap();
    write_wav_with_album(&album_two.join("01 - song.wav"), "Album Two");
    write_real_png(&album_two.join("front.png"), 400, 400);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.imported, 1);

    let row: (Option<String>,) =
        sqlx::query_as("SELECT image_path FROM artists").fetch_one(&pool).await.unwrap();
    assert_eq!(row.0.as_deref(), Some(first.as_str()), "существующая обложка не затирается");
    let stored = std::fs::read(paths.data_dir.join(&first)).unwrap();
    assert_eq!(stored, std::fs::read(album_one.join("front.png")).unwrap());
}
