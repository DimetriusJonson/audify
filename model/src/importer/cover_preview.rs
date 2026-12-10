//! Small JPEG previews for cover images (plan: `doc/cover-preview-plan.md`).
//!
//! Every stored cover (album or artist) gets a derivative next to the original:
//! `covers/<kind>/previews/<name>.jpg`, longest side ≤ [`PREVIEW_MAX_SIDE`],
//! aspect ratio kept (no crop, no upscale). The API serves the preview by
//! default and falls back to the original whenever the preview is missing.

use std::path::{Path, PathBuf};

use tracing::warn;

use crate::config::AppPaths;
use crate::db::DbPool;

/// Longest side of a preview, in pixels — enough for cards and lists.
pub const PREVIEW_MAX_SIDE: u32 = 320;

/// JPEG encoding quality for previews.
const PREVIEW_QUALITY: u8 = 78;

/// Covers larger than this are rejected before decoding (protection against
/// pathological PNG/BMP files).
pub const MAX_COVER_BYTES: u64 = 32 * 1024 * 1024;

/// Hard cap on decoded image dimensions.
const MAX_DECODE_SIDE: u32 = 20_000;

/// A stored cover: the original plus (best effort) its preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCover {
    /// Data-dir-relative path, e.g. `covers/albums/<name>.<ext>`.
    pub original_rel: String,
    /// `covers/<kind>/previews/<name>.jpg`; `None` when preview generation
    /// failed — the API falls back to the original in that case.
    pub preview_rel: Option<String>,
}

/// `covers/<kind>/<name>.<ext>` → `covers/<kind>/previews/<name>.jpg`.
/// `None` for anything that is not a cover file directly under `covers/<kind>/`.
pub fn preview_rel_for_cover(rel: &str) -> Option<String> {
    let mut parts = rel.split('/');
    if parts.next()? != "covers" {
        return None;
    }
    let kind = parts.next()?;
    let file = parts.next()?;
    if parts.next().is_some() || kind.is_empty() || kind == "previews" || file_is_empty(file) {
        return None;
    }
    let stem = Path::new(file).file_stem()?.to_str()?;
    if stem.is_empty() {
        return None;
    }
    Some(format!("covers/{kind}/previews/{stem}.jpg"))
}

fn file_is_empty(file: &str) -> bool {
    file.is_empty()
}

/// Resolves a data-dir-relative path, rejecting traversal outside the data dir.
fn data_path(paths: &AppPaths, rel: &str) -> Option<PathBuf> {
    let candidate = paths.data_dir.join(rel);
    if crate::sanitize::is_within(&paths.data_dir, &candidate) {
        Some(candidate)
    } else {
        None
    }
}

/// Writes the original under `covers/<kind>/<name>.<ext>` (hash-based naming:
/// a re-store of the same bytes reuses the file) and returns its data-dir
/// relative path, or `None` on I/O failure.
fn store_original(
    covers_dir: &Path,
    kind: &str,
    name: &str,
    ext: Option<&str>,
    data: &[u8],
) -> Option<String> {
    let ext = ext.filter(|e| !e.is_empty() && e.len() <= 5).unwrap_or("img");
    let dir = covers_dir.join(kind);
    std::fs::create_dir_all(&dir).ok()?;
    let file_name = format!("{name}.{ext}");
    let path = dir.join(&file_name);
    if !path.exists() {
        std::fs::write(&path, data).ok()?;
    }
    Some(format!("covers/{kind}/{file_name}"))
}

/// Decodes `input`, downscales it so the longest side is at most `max_side`
/// (never upscales), flattens transparency onto white and encodes JPEG.
pub fn generate_preview_bytes(input: &[u8], max_side: u32) -> Result<Vec<u8>, String> {
    use std::io::Cursor;

    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    use image::{DynamicImage, ImageBuffer, ImageEncoder, ImageReader, Limits, Rgb, Rgba};

    if input.is_empty() {
        return Err("пустые данные изображения".to_string());
    }
    if input.len() as u64 > MAX_COVER_BYTES {
        return Err(format!(
            "изображение больше {} МБ",
            MAX_COVER_BYTES / (1024 * 1024)
        ));
    }

    let mut reader = ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .map_err(|e| format!("не удалось определить формат изображения: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img: DynamicImage =
        reader.decode().map_err(|e| format!("декодирование изображения: {e}"))?;

    // Downscale only: an image that already fits keeps its size.
    let (w, h) = (img.width(), img.height());
    let long_side = w.max(h);
    let img = if max_side > 0 && long_side > max_side {
        let scale = f64::from(max_side) / f64::from(long_side);
        let nw = (f64::from(w) * scale).round().max(1.0) as u32;
        let nh = (f64::from(h) * scale).round().max(1.0) as u32;
        img.resize_exact(nw, nh, FilterType::Triangle)
    } else {
        img
    };

    // JPEG has no alpha: composite onto white so transparent logos stay readable.
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let mut rgb = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let Rgba([r, g, b, a]) = *px;
        let blend = |c: u8| (u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a))) / 255;
        rgb.put_pixel(x, y, Rgb([blend(r) as u8, blend(g) as u8, blend(b) as u8]));
    }

    let mut out = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut out, PREVIEW_QUALITY)
        .write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("JPEG-кодирование: {e}"))?;
    Ok(out.into_inner())
}

/// Writes (or links to an already existing) preview file
/// `covers/<kind>/previews/<name>.jpg`. Returns its data-dir-relative path;
/// the error message is user-ready.
fn write_preview_file(
    covers_dir: &Path,
    kind: &str,
    name: &str,
    data: &[u8],
) -> Result<String, String> {
    let rel = format!("covers/{kind}/previews/{name}.jpg");
    let path = covers_dir.join(kind).join("previews").join(format!("{name}.jpg"));
    if path.exists() {
        return Ok(rel);
    }
    let bytes = generate_preview_bytes(data, PREVIEW_MAX_SIDE)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("не удалось создать папку превью: {e}"))?;
    }
    std::fs::write(&path, &bytes).map_err(|e| format!("не удалось записать превью: {e}"))?;
    Ok(rel)
}

/// Stores the original under `covers/<kind>/` together with a best-effort
/// preview. `None` only when the original itself could not be written; a
/// preview failure leaves `preview_rel` at `None` (the API falls back to the
/// original), is logged, and never fatal.
pub fn store_cover_and_preview(
    covers_dir: &Path,
    kind: &str,
    name: &str,
    ext: Option<&str>,
    data: &[u8],
) -> Option<StoredCover> {
    let original_rel = store_original(covers_dir, kind, name, ext, data)?;
    let preview_rel = write_preview_file(covers_dir, kind, name, data)
        .map_err(|e| warn!(error = %e, kind, name, "превью обложки не создано"))
        .ok();
    Some(StoredCover { original_rel, preview_rel })
}

/// Like [`store_cover_and_preview`], but a preview failure is an error — used
/// for the manual cover picker, where the user should see it instead of
/// silently accumulating covers without previews.
pub fn store_cover_and_preview_strict(
    covers_dir: &Path,
    kind: &str,
    name: &str,
    ext: Option<&str>,
    data: &[u8],
) -> Result<StoredCover, String> {
    let original_rel = store_original(covers_dir, kind, name, ext, data)
        .ok_or_else(|| "не удалось записать файл обложки".to_string())?;
    let preview_rel = write_preview_file(covers_dir, kind, name, data)?;
    Ok(StoredCover {
        original_rel,
        preview_rel: Some(preview_rel),
    })
}

/// Generates (or links to an already existing) preview for a stored original
/// and returns its data-dir-relative path. Used by the backfill; `None` when
/// the original is missing, undecodable or the preview could not be written.
pub fn ensure_preview(paths: &AppPaths, original_rel: &str) -> Option<String> {
    let preview_rel = preview_rel_for_cover(original_rel)?;
    if data_path(paths, &preview_rel)?.exists() {
        return Some(preview_rel);
    }
    let original = data_path(paths, original_rel)?;
    let data = std::fs::read(&original).ok()?;
    let kind = original_rel.split('/').nth(1)?;
    let name = Path::new(original_rel).file_stem()?.to_str()?;
    write_preview_file(&paths.covers_dir, kind, name, &data).ok()
}

/// One-off, idempotent backfill (plan §9): generates previews for album covers,
/// artist images and gallery images that predate the feature. Rows whose preview
/// file already exists are only linked in the database; missing/broken files are
/// logged and skipped. Returns the number of rows updated.
pub async fn backfill_cover_previews(pool: &DbPool, paths: &AppPaths) -> usize {
    let mut updated = 0usize;

    let albums: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, cover_path FROM albums \
         WHERE cover_path IS NOT NULL AND cover_preview_path IS NULL",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for (album_id, cover_rel) in albums {
        let Some(preview_rel) = ensure_preview(paths, &cover_rel) else {
            warn!(album_id, cover = %cover_rel, "backfill: превью альбома не создано");
            continue;
        };
        let Ok(result) = sqlx::query(
            "UPDATE albums SET cover_preview_path = ? WHERE id = ? AND cover_preview_path IS NULL",
        )
        .bind(&preview_rel)
        .bind(album_id)
        .execute(pool)
        .await
        else {
            continue;
        };
        updated += result.rows_affected() as usize;
    }

    let artists: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, image_path FROM artists \
         WHERE image_path IS NOT NULL AND image_preview_path IS NULL",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for (artist_id, image_rel) in artists {
        let Some(preview_rel) = ensure_preview(paths, &image_rel) else {
            warn!(artist_id, image = %image_rel, "backfill: превью артиста не создано");
            continue;
        };
        let Ok(result) = sqlx::query(
            "UPDATE artists SET image_preview_path = ? WHERE id = ? AND image_preview_path IS NULL",
        )
        .bind(&preview_rel)
        .bind(artist_id)
        .execute(pool)
        .await
        else {
            continue;
        };
        updated += result.rows_affected() as usize;
    }

    // Gallery images (the album-page slider): same treatment, preview_path column.
    let gallery: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, path FROM album_images \
         WHERE path IS NOT NULL AND preview_path IS NULL",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for (image_id, original_rel) in gallery {
        let Some(preview_rel) = ensure_preview(paths, &original_rel) else {
            warn!(image_id, image = %original_rel, "backfill: не удалось создать превью фото альбома");
            continue;
        };
        let Ok(result) = sqlx::query(
            "UPDATE album_images SET preview_path = ? WHERE id = ? AND preview_path IS NULL",
        )
        .bind(preview_rel)
        .bind(image_id)
        .execute(pool)
        .await
        else {
            continue;
        };
        updated += result.rows_affected() as usize;
    }

    updated
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real, decodable PNG of the given size (the header-only stubs used by
    /// the `covers` tests cannot be decoded).
    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        use image::{DynamicImage, ImageBuffer, Rgba};
        let img = ImageBuffer::from_fn(width, height, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cover-preview-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `<temp>/covers` — the directory the store functions receive in production
    /// (`AppPaths::covers_dir`).
    fn covers_dir(tag: &str) -> PathBuf {
        let dir = temp_dir(tag);
        let covers = dir.join("covers");
        std::fs::create_dir_all(&covers).unwrap();
        covers
    }

    #[test]
    fn preview_is_jpeg_and_downscaled() {
        let big = png_bytes(800, 400);
        let preview = generate_preview_bytes(&big, PREVIEW_MAX_SIDE).unwrap();
        assert_eq!(&preview[0..2], &[0xFF, 0xD8], "превью — JPEG");

        let img = image::load_from_memory(&preview).unwrap();
        assert_eq!(img.width(), 320);
        assert_eq!(img.height(), 160);
    }

    #[test]
    fn preview_never_upscales() {
        let small = png_bytes(100, 60);
        let preview = generate_preview_bytes(&small, PREVIEW_MAX_SIDE).unwrap();
        let img = image::load_from_memory(&preview).unwrap();
        assert_eq!(img.width(), 100);
        assert_eq!(img.height(), 60);
    }

    #[test]
    fn garbage_input_is_an_error() {
        assert!(generate_preview_bytes("не изображение".as_bytes(), PREVIEW_MAX_SIDE).is_err());
        assert!(generate_preview_bytes(&[], PREVIEW_MAX_SIDE).is_err());
    }

    #[test]
    fn preview_rel_is_deterministic() {
        assert_eq!(
            preview_rel_for_cover("covers/albums/abc123.png").as_deref(),
            Some("covers/albums/previews/abc123.jpg")
        );
        assert_eq!(
            preview_rel_for_cover("covers/artists/abc123.WEBP").as_deref(),
            Some("covers/artists/previews/abc123.jpg")
        );
        assert_eq!(preview_rel_for_cover("media/track.mp3"), None);
        assert_eq!(preview_rel_for_cover("covers/albums"), None);
        assert_eq!(preview_rel_for_cover("covers/albums/sub/x.png"), None);
        assert_eq!(preview_rel_for_cover("covers/previews/x.jpg"), None);
    }

    #[test]
    fn store_writes_original_and_preview() {
        let covers = covers_dir("store");
        let dir = covers.parent().unwrap().to_path_buf();
        let data = png_bytes(640, 640);

        let stored = store_cover_and_preview(&covers, "albums", "hash1", Some("png"), &data).unwrap();
        assert_eq!(stored.original_rel, "covers/albums/hash1.png");
        assert_eq!(
            stored.preview_rel.as_deref(),
            Some("covers/albums/previews/hash1.jpg")
        );
        assert!(dir.join("covers/albums/hash1.png").exists());
        assert!(dir.join("covers/albums/previews/hash1.jpg").exists());

        // The same hash re-stored reuses both files.
        let again = store_cover_and_preview(&covers, "albums", "hash1", Some("png"), &data).unwrap();
        assert_eq!(again, stored);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn undecodable_original_stores_without_preview() {
        let covers = covers_dir("broken");
        let dir = covers.parent().unwrap().to_path_buf();
        let stored =
            store_cover_and_preview(&covers, "artists", "hash2", Some("png"), "мусор".as_bytes()).unwrap();
        assert_eq!(stored.original_rel, "covers/artists/hash2.png");
        assert_eq!(stored.preview_rel, None);
        assert!(dir.join("covers/artists/hash2.png").exists());

        // The strict variant fails instead.
        assert!(
            store_cover_and_preview_strict(&covers, "artists", "hash3", Some("png"), "мусор".as_bytes())
                .is_err()
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ensure_preview_links_an_existing_file() {
        let dir = temp_dir("ensure");
        std::fs::create_dir_all(dir.join("covers/albums/previews")).unwrap();
        std::fs::write(dir.join("covers/albums/abc.png"), b"x").unwrap();
        std::fs::write(dir.join("covers/albums/previews/abc.jpg"), b"preview").unwrap();

        // The preview file exists even though the original is undecodable:
        // it is linked in, not regenerated.
        let paths = AppPaths {
            data_dir: dir.clone(),
            media_dir: dir.join("media"),
            covers_dir: dir.join("covers"),
            db_path: dir.join("library.db"),
        };
        assert_eq!(
            ensure_preview(&paths, "covers/albums/abc.png").as_deref(),
            Some("covers/albums/previews/abc.jpg")
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}