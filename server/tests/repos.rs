//! Integration tests for the repository layer on a temporary SQLite database.

use server::{db, models, repo};

async fn pool() -> db::DbPool {
    db::create_temp_pool("repos").await
}

#[tokio::test]
async fn playlists_crud_and_ordering() {
    let pool = pool().await;

    let playlist = repo::playlists::create(&pool, "Челл", Some("поп"), None).await.unwrap();
    assert_eq!(playlist.title, "Челл");
    assert_eq!(playlist.track_count, 0);

    // One artist, one album, two tracks to place in the playlist.
    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let album_id: (i64,) =
        sqlx::query_as("INSERT INTO albums (artist_id, title) VALUES (?, 'Альбом') RETURNING id")
            .bind(artist_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();

    for name in ["Трек один", "Трек два"] {
        sqlx::query(
            "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, ?, 1000, ?, ?, ?)",
        )
        .bind(artist_id.0)
        .bind(album_id.0)
        .bind(name)
        .bind(format!("media/{name}.wav"))
        .bind(format!("hash-{name}"))
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
    }

    let tracks: Vec<(i64,)> =
        sqlx::query_as("SELECT id FROM tracks ORDER BY id").fetch_all(&pool).await.unwrap();
    let (t1, t2) = (tracks[0].0, tracks[1].0);

    repo::playlists::add_track(&pool, playlist.id, t1).await.unwrap();
    repo::playlists::add_track(&pool, playlist.id, t2).await.unwrap();
    // Re-adding is a no-op.
    repo::playlists::add_track(&pool, playlist.id, t1).await.unwrap();

    let detail = repo::playlists::detail(&pool, playlist.id).await.unwrap();
    assert_eq!(detail.tracks.len(), 2);
    assert_eq!(detail.playlist.track_count, 2);

    // Reorder: t2 first.
    let detail = repo::playlists::reorder(&pool, playlist.id, &[t2, t1]).await.unwrap();
    assert_eq!(detail.tracks[0].id, t2);
    assert_eq!(detail.tracks[1].id, t1);

    // Remove.
    repo::playlists::remove_track(&pool, playlist.id, t1).await.unwrap();
    let detail = repo::playlists::detail(&pool, playlist.id).await.unwrap();
    assert_eq!(detail.tracks.len(), 1);

    // Update.
    let updated =
        repo::playlists::update(&pool, playlist.id, Some("Новое"), None, Some("")).await.unwrap();
    assert_eq!(updated.title, "Новое");
    assert!(updated.description.is_none());

    repo::playlists::delete(&pool, playlist.id).await.unwrap();
    assert!(repo::playlists::detail(&pool, playlist.id).await.is_err());
}

#[tokio::test]
async fn delete_playlist_leaves_library_intact() {
    let pool = pool().await;

    let mut playlist = repo::playlists::create(&pool, "Челл", None, None).await.unwrap();
    sqlx::query("UPDATE playlists SET cover_path = 'covers/playlists/p.jpg' WHERE id = ?")
        .bind(playlist.id)
        .execute(&pool)
        .await
        .unwrap();
    playlist.cover_path = Some("covers/playlists/p.jpg".to_string());

    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let album_id: (i64,) =
        sqlx::query_as("INSERT INTO albums (artist_id, title) VALUES (?, 'Альбом') RETURNING id")
            .bind(artist_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, ?, 'Трек', 1000, 'media/a.mp3', 'h1', ?)",
    )
    .bind(artist_id.0)
    .bind(album_id.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    let track_id: (i64,) =
        sqlx::query_as("SELECT id FROM tracks LIMIT 1").fetch_one(&pool).await.unwrap();

    repo::playlists::add_track(&pool, playlist.id, track_id.0).await.unwrap();

    // The delete reports exactly one file to remove: the playlist's own cover.
    let files = repo::playlists::delete(&pool, playlist.id).await.unwrap();
    assert_eq!(files, vec!["covers/playlists/p.jpg".to_string()]);

    // The playlist and its memberships are gone…
    let playlists: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM playlists").fetch_one(&pool).await.unwrap();
    let memberships: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM playlist_tracks").fetch_one(&pool).await.unwrap();
    assert_eq!((playlists.0, memberships.0), (0, 0));

    // …while the library — artists, albums, tracks and their file paths — survives.
    let artists: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM artists").fetch_one(&pool).await.unwrap();
    let albums: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM albums").fetch_one(&pool).await.unwrap();
    let tracks: Vec<(String,)> =
        sqlx::query_as("SELECT path FROM tracks").fetch_all(&pool).await.unwrap();
    assert_eq!(artists.0, 1);
    assert_eq!(albums.0, 1);
    assert_eq!(tracks, vec![("media/a.mp3".to_string(),)]);

    assert!(repo::playlists::delete(&pool, playlist.id).await.is_err());
}

#[tokio::test]
async fn delete_track_removes_the_row_and_reports_the_audio_path() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let album_id: (i64,) =
        sqlx::query_as("INSERT INTO albums (artist_id, title) VALUES (?, 'Альбом') RETURNING id")
            .bind(artist_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, ?, 'Трек', 1000, 'media/a.mp3', 'h1', ?)",
    )
    .bind(artist_id.0)
    .bind(album_id.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    let track_id: (i64,) =
        sqlx::query_as("SELECT id FROM tracks LIMIT 1").fetch_one(&pool).await.unwrap();

    // Peripheral rows cascade away with the track.
    let playlist = repo::playlists::create(&pool, "Челл", None, None).await.unwrap();
    repo::playlists::add_track(&pool, playlist.id, track_id.0).await.unwrap();
    sqlx::query("INSERT INTO play_history (track_id, played_at) VALUES (?, ?)")
        .bind(track_id.0)
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();

    let files = repo::library::delete_track(&pool, track_id.0).await.unwrap();
    assert_eq!(files, vec!["media/a.mp3".to_string()]);

    let tracks: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tracks").fetch_one(&pool).await.unwrap();
    let memberships: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM playlist_tracks").fetch_one(&pool).await.unwrap();
    let history: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM play_history").fetch_one(&pool).await.unwrap();
    let fts: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tracks_fts").fetch_one(&pool).await.unwrap();
    assert_eq!((tracks.0, memberships.0, history.0, fts.0), (0, 0, 0, 0));

    // The album and the playlist itself survive.
    let albums: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM albums").fetch_one(&pool).await.unwrap();
    let playlists: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM playlists").fetch_one(&pool).await.unwrap();
    assert_eq!((albums.0, playlists.0), (1, 1));

    // Deleting the same track again is a 404.
    assert!(repo::library::delete_track(&pool, track_id.0).await.is_err());
}

#[tokio::test]
async fn search_finds_tracks_artists_albums() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name) VALUES ('Радио Тараканы')")
        .execute(&pool)
        .await
        .unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Радио Тараканы'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO albums (artist_id, title) VALUES (?, 'Вся музыка')")
        .bind(artist_id.0)
        .execute(&pool)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, (SELECT id FROM albums LIMIT 1), 'Поезд в огне', 1000, 'media/x.wav', 'h1', ?)",
    )
    .bind(artist_id.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();

    let results = repo::library::search(&pool, "поезд", 20).await.unwrap();
    assert_eq!(results.tracks.len(), 1);
    assert_eq!(results.tracks[0].title, "Поезд в огне");

    // Начало слова в названии тоже находится: FTS-токены идут с префикс-звёздочкой.
    let results = repo::library::search(&pool, "поезд в ог", 20).await.unwrap();
    assert_eq!(results.tracks.len(), 1);
    // Регистр не важен.
    let results = repo::library::search(&pool, "ПОЕЗД В ОГН", 20).await.unwrap();
    assert_eq!(results.tracks.len(), 1);

    let results = repo::library::search(&pool, "Тараканы", 20).await.unwrap();
    assert_eq!(results.artists.len(), 1);

    // LIKE/NOCASE сворачивают регистр только для ASCII — имена артистов и
    // альбомов ищутся через FTS, где регистр не важен и для кириллицы.
    let results = repo::library::search(&pool, "таРАКАНы", 20).await.unwrap();
    assert_eq!(results.artists.len(), 1);
    let results = repo::library::search(&pool, "ВСЯ", 20).await.unwrap();
    assert_eq!(results.albums.len(), 1);

    let results = repo::library::search(&pool, "Вся", 20).await.unwrap();
    assert_eq!(results.albums.len(), 1);

    // Quotes in the query must not break the FTS syntax.
    let results = repo::library::search(&pool, "\" OR \"1", 20).await.unwrap();
    assert!(results.tracks.is_empty());
}

#[tokio::test]
async fn track_view_exposes_loudness_lufs() {
    let pool = pool().await;

    // A track with a finished analysis carries its loudness in TrackView…
    let track_id = add_queued_track(&pool, "Loud Track").await;
    sqlx::query("UPDATE track_analysis SET status = 'done', version = 1, loudness_lufs = -9.5 WHERE track_id = ?")
        .bind(track_id)
        .execute(&pool)
        .await
        .unwrap();

    let tracks = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 1);
    assert_eq!(tracks.tracks[0].loudness_lufs, Some(-9.5));

    // …while a track without analysis rows reports None.
    sqlx::query("INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
                 VALUES ((SELECT id FROM artists LIMIT 1), 'Без анализа', 1000, 'media/n.wav', 'hash-n', ?)")
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
    let tracks = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 2);
    let loudness: Vec<Option<f64>> = tracks.tracks.iter().map(|t| t.loudness_lufs).collect();
    assert!(loudness.contains(&Some(-9.5)));
    assert!(loudness.contains(&None));
}

/// Album mode (plan §5) targets the album mean: `album_loudness_lufs` is the
/// average of the album's finished analyses, `sample_peak_dbfs` (plan §6)
/// rides along for the player's peak cap.
#[tokio::test]
async fn track_view_exposes_album_loudness_and_peak() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let album_id: (i64,) =
        sqlx::query_as("INSERT INTO albums (artist_id, title) VALUES (?, 'Альбом') RETURNING id")
            .bind(artist_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();

    for (i, lufs) in [(-12.0f64), (-6.0)].into_iter().enumerate() {
        let id: (i64,) = sqlx::query_as(
            "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, ?, 1000, ?, ?, ?) RETURNING id",
        )
        .bind(artist_id.0)
        .bind(album_id.0)
        .bind(format!("Альбомный трек {i}"))
        .bind(format!("media/a{i}.wav"))
        .bind(format!("hash-a{i}"))
        .bind(models::now_rfc3339())
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO track_analysis (track_id, status, version, loudness_lufs, sample_peak_dbfs) \
             VALUES (?, 'done', 2, ?, -1.5)",
        )
        .bind(id.0)
        .bind(lufs)
        .execute(&pool)
        .await
        .unwrap();
    }
    // An album-less track keeps `album_loudness_lufs` null.
    let other = add_queued_track(&pool, "Одиночка").await;
    sqlx::query(
        "UPDATE track_analysis SET status = 'done', version = 2, loudness_lufs = 0.0 \
                 WHERE track_id = ?",
    )
    .bind(other)
    .execute(&pool)
    .await
    .unwrap();

    let tracks = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 3);
    let album: Vec<Option<f64>> = tracks.tracks.iter().map(|t| t.album_loudness_lufs).collect();
    // Both album tracks see the album mean (-12 + -6) / 2 = -9; the
    // album-less track stays None.
    assert_eq!(album.iter().filter(|v| v.is_some()).count(), 2);
    for v in album.iter().flatten() {
        assert!((v + 9.0).abs() < 1e-9, "album mean {v}");
    }
    // The peaks travel with the rows for the player's cap.
    let peaks: Vec<Option<f64>> = tracks.tracks.iter().map(|t| t.sample_peak_dbfs).collect();
    assert_eq!(peaks.iter().filter(|p| p.is_some()).count(), 2);
}

#[tokio::test]
async fn recent_returns_played_albums_artists_and_playlists() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name) VALUES ('A')").execute(&pool).await.unwrap();
    let artist_id: (i64,) =
        sqlx::query_as("SELECT id FROM artists WHERE name = 'A'").fetch_one(&pool).await.unwrap();
    let album_id: (i64,) =
        sqlx::query_as("INSERT INTO albums (artist_id, title) VALUES (?, 'Альбом') RETURNING id")
            .bind(artist_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    let playlist = repo::playlists::create(&pool, "Челл", None, None).await.unwrap();

    for i in 0..3 {
        sqlx::query(
            "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, ?, 1000, ?, ?, ?)",
        )
        .bind(artist_id.0)
        .bind(album_id.0)
        .bind(format!("Т{i}"))
        .bind(format!("media/t{i}.wav"))
        .bind(format!("h{i}"))
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
        if i < 2 {
            repo::playlists::add_track(&pool, playlist.id, i + 1).await.unwrap();
        }
    }

    let all = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    let (t1, t2, t3) = (all.tracks[0].id, all.tracks[1].id, all.tracks[2].id);

    // Nothing played: the shelf is empty.
    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert!(recent.items.is_empty());

    // A listen without a source (library playback) registers the track's
    // album — and only the album, never its artist.
    repo::history::mark_played(&pool, t1, None, &Default::default()).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert_eq!(recent.items.len(), 1);
    assert!(matches!(
        recent.items.first(),
        Some(models::RecentItem::Album { item, .. }) if item.id == album_id.0
    ));

    // An artist-context listen registers the artist card — and only it, no
    // extra album card for the same listen.
    std::thread::sleep(std::time::Duration::from_millis(5));
    let artist_ctx =
        repo::history::PlayContext { source: Some("artist".to_string()), ..Default::default() };
    repo::history::mark_played(&pool, t2, None, &artist_ctx).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert_eq!(recent.items.len(), 2);
    // The most recent listen comes first, whatever the kind.
    assert!(matches!(
        recent.items.first(),
        Some(models::RecentItem::Artist { item, .. }) if item.id == artist_id.0
    ));

    // A playlist listen adds the playlist card; the track's album and artist
    // are refreshed too (CODE_REVIEW №8: прослушивание из плейлиста
    // засчитывается и альбому, и артисту).
    std::thread::sleep(std::time::Duration::from_millis(5));
    let playlist_ctx =
        repo::history::PlayContext { source: Some("playlist".to_string()), ..Default::default() };
    repo::history::mark_played(&pool, t2, Some(playlist.id), &playlist_ctx).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert_eq!(recent.items.len(), 3);
    // Карточка плейлиста есть; альбом и артист того же трека обновлены, а не
    // продублированы (все три карточки делят один `played_at` — порядок
    // между ними нестабилен, проверяем состав).
    assert!(recent.items.iter().any(|i| matches!(
        i,
        models::RecentItem::Playlist { item, .. } if item.id == playlist.id
    )));
    assert_eq!(
        recent.items.iter().filter(|i| matches!(i, models::RecentItem::Album { .. })).count(),
        1
    );
    assert_eq!(
        recent.items.iter().filter(|i| matches!(i, models::RecentItem::Artist { .. })).count(),
        1
    );

    // play_count and history still work as before.
    let track = repo::library::get_track(&pool, t2).await.unwrap();
    assert_eq!(track.play_count, 2);
    assert!(track.last_played_at.is_some());

    // The untouched track never shows up.
    let all = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert!(all.tracks.iter().any(|t| t.id == t3));

    // A smart-playlist listen registers the preset itself plus the track's
    // album and artist cards (CODE_REVIEW №8).
    sqlx::query("INSERT INTO artists (name) VALUES ('Смарт-артист')").execute(&pool).await.unwrap();
    let smart_artist: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Смарт-артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO albums (artist_id, title) VALUES (?, 'Смарт-альбом')")
        .bind(smart_artist.0)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, (SELECT id FROM albums WHERE title = 'Смарт-альбом'), 'Т смат', 1000, 'media/s.wav', 'hs', ?)",
    )
    .bind(smart_artist.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    let smart_track: (i64,) = sqlx::query_as("SELECT id FROM tracks WHERE path = 'media/s.wav'")
        .fetch_one(&pool)
        .await
        .unwrap();

    let context = repo::history::PlayContext {
        smart_key: Some("evening".to_string()),
        source: Some("smart".to_string()),
        ..Default::default()
    };
    repo::history::mark_played(&pool, smart_track.0, None, &context).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert!(
        recent
            .items
            .iter()
            .any(|i| matches!(i, models::RecentItem::Smart { item, .. } if item.key == "evening"))
    );
    // The smart listen's album and artist stay out of the shelves
    // (умная подборка регистрирует только свою карточку).
    assert!(!recent.items.iter().any(
        |i| matches!(i, models::RecentItem::Album { item, .. } if item.title == "Смарт-альбом")
    ));
    assert!(!recent.items.iter().any(
        |i| matches!(i, models::RecentItem::Artist { item, .. } if item.name == "Смарт-артист")
    ));
    // …while the regular listens are still there.
    assert_eq!(
        recent.items.iter().filter(|i| matches!(i, models::RecentItem::Album { .. })).count(),
        1
    );
    assert_eq!(
        recent.items.iter().filter(|i| matches!(i, models::RecentItem::Artist { .. })).count(),
        1
    );
    // The newest listen is the smart one — it comes first, whatever the kind.
    assert!(matches!(
        recent.items.first(),
        Some(models::RecentItem::Smart { item, .. }) if item.key == "evening"
    ));
}

/// CODE_REVIEW №8: 30 прослушиваний альбомов + 1 прослушивание артиста при
/// `limit=10` — артист всё равно в выдаче (квота на тип + добор).
#[tokio::test]
async fn recent_quota_keeps_a_single_artist_among_many_albums() {
    let pool = pool().await;

    // 30 альбомов у разных артистов, у каждого один трек.
    for i in 0..30 {
        sqlx::query("INSERT INTO artists (name) VALUES (?)")
            .bind(format!("Артист {i}"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO albums (artist_id, title) VALUES ((SELECT id FROM artists WHERE name = ?), ?)")
            .bind(format!("Артист {i}"))
            .bind(format!("Альбом {i}"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
             VALUES ((SELECT id FROM artists WHERE name = ?), \
                     (SELECT id FROM albums WHERE title = ?), ?, 1000, ?, ?, ?)",
        )
        .bind(format!("Артист {i}"))
        .bind(format!("Альбом {i}"))
        .bind(format!("Т{i}"))
        .bind(format!("media/a{i}.wav"))
        .bind(format!("ha{i}"))
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
    }

    // 30 свежих прослушиваний альбомов (без источника).
    for i in 0..30 {
        let track: (i64,) =
            sqlx::query_as("SELECT id FROM tracks WHERE path = ?")
                .bind(format!("media/a{i}.wav"))
                .fetch_one(&pool)
                .await
                .unwrap();
        repo::history::mark_played(&pool, track.0, None, &Default::default()).await.unwrap();
    }

    // Прослушивание артиста, но СТАРШЕ всех альбомных.
    sqlx::query("INSERT INTO artists (name) VALUES ('Старый артист')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
         VALUES ((SELECT id FROM artists WHERE name = 'Старый артист'), 'Старый трек', 1000, 'media/old.wav', 'ho', ?)",
    )
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    let old_track: (i64,) =
        sqlx::query_as("SELECT id FROM tracks WHERE path = 'media/old.wav'").fetch_one(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO play_history (track_id, played_at, source) \
         VALUES (?, '2020-01-01T00:00:00.000Z', 'artist')",
    )
    .bind(old_track.0)
    .execute(&pool)
    .await
    .unwrap();

    let recent = repo::library::recent(&pool, 10).await.unwrap();
    assert_eq!(recent.items.len(), 10);
    assert!(
        recent.items.iter().any(
            |i| matches!(i, models::RecentItem::Artist { item, .. } if item.name == "Старый артист")
        ),
        "одиночное прослушивание артиста вытеснено 30 альбомами при limit=10"
    );
}

#[tokio::test]
async fn delete_artist_removes_everything_and_reports_files() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name, image_path) VALUES ('Артист', 'covers/artists/a.jpg')")
        .execute(&pool)
        .await
        .unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO albums (artist_id, title, cover_path) VALUES (?, 'Альбом', 'covers/albums/a.jpg')",
    )
    .bind(artist_id.0)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, (SELECT id FROM albums LIMIT 1), 'Трек', 1000, 'media/a.mp3', 'h1', ?)",
    )
    .bind(artist_id.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO album_images (album_id, path, position) \
         VALUES ((SELECT id FROM albums LIMIT 1), 'covers/albums/g1.png', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let files = repo::library::delete_artist(&pool, artist_id.0).await.unwrap();
    assert!(files.contains(&"media/a.mp3".to_string()));
    assert!(files.contains(&"covers/albums/a.jpg".to_string()));
    assert!(files.contains(&"covers/artists/a.jpg".to_string()));
    assert!(files.contains(&"covers/albums/g1.png".to_string()));

    let artists: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM artists").fetch_one(&pool).await.unwrap();
    let albums: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM albums").fetch_one(&pool).await.unwrap();
    let tracks: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tracks").fetch_one(&pool).await.unwrap();
    assert_eq!((artists.0, albums.0, tracks.0), (0, 0, 0));

    // A second delete is a 404.
    assert!(repo::library::delete_artist(&pool, artist_id.0).await.is_err());
}

#[tokio::test]
async fn delete_album_removes_its_tracks_and_reports_files() {
    let pool = pool().await;

    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO albums (artist_id, title, cover_path) VALUES (?, 'Альбом', 'covers/albums/a.jpg')",
    )
    .bind(artist_id.0)
    .execute(&pool)
    .await
    .unwrap();
    let album_id: (i64,) =
        sqlx::query_as("SELECT id FROM albums LIMIT 1").fetch_one(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO tracks (artist_id, album_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, ?, 'Трек', 1000, 'media/a.mp3', 'h1', ?)",
    )
    .bind(artist_id.0)
    .bind(album_id.0)
    .bind(models::now_rfc3339())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO album_images (album_id, path, position) VALUES (?, 'covers/albums/g1.png', 0)",
    )
    .bind(album_id.0)
    .execute(&pool)
    .await
    .unwrap();

    let files = repo::library::delete_album(&pool, album_id.0).await.unwrap();
    assert!(files.contains(&"media/a.mp3".to_string()));
    assert!(files.contains(&"covers/albums/a.jpg".to_string()));
    assert!(files.contains(&"covers/albums/g1.png".to_string()));

    // The artist survives; only the album and its track are gone.
    let artists: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM artists").fetch_one(&pool).await.unwrap();
    let albums: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM albums").fetch_one(&pool).await.unwrap();
    let tracks: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tracks").fetch_one(&pool).await.unwrap();
    assert_eq!((artists.0, albums.0, tracks.0), (1, 0, 0));

    assert!(repo::library::delete_album(&pool, album_id.0).await.is_err());
}

#[tokio::test]
async fn settings_roundtrip() {
    let pool = pool().await;
    assert!(repo::settings::get(&pool, "player.volume").await.unwrap().is_none());

    repo::settings::set(&pool, "player.volume", "0.8").await.unwrap();
    repo::settings::set(&pool, "player.volume", "0.5").await.unwrap();
    assert_eq!(repo::settings::get(&pool, "player.volume").await.unwrap(), Some("0.5".to_string()));

    let all = repo::settings::all(&pool).await.unwrap();
    assert_eq!(all.get("player.volume").map(String::as_str), Some("0.5"));
}

// ---------------------------------------------------------------------------
// Background analysis queue (CODE_REVIEW №11): stale-attempt guards, the
// retry ladder, and the claim/queue invariants the workers rely on.
// ---------------------------------------------------------------------------

use chrono::Utc;
use server::repo::analysis::JobOutcome;

/// One artist, one track, queued for analysis. Returns the track id.
async fn add_queued_track(pool: &db::DbPool, title: &str) -> i64 {
    sqlx::query("INSERT OR IGNORE INTO artists (name) VALUES ('Артист')")
        .execute(pool)
        .await
        .unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(pool)
        .await
        .unwrap();
    let track_id: (i64,) = sqlx::query_as(
        "INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
         VALUES (?, ?, 200000, ?, ?, ?) RETURNING id",
    )
    .bind(artist_id.0)
    .bind(title)
    .bind(format!("media/{title}.mp3"))
    .bind(format!("hash-{title}"))
    .bind(models::now_rfc3339())
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO track_analysis (track_id, status, version) VALUES (?, 'pending', 0)")
        .bind(track_id.0)
        .execute(pool)
        .await
        .unwrap();
    track_id.0
}

async fn add_identification_track(pool: &db::DbPool, title: &str) -> i64 {
    let track_id = add_queued_track(pool, title).await;
    sqlx::query("INSERT INTO track_identification (track_id, status, version) VALUES (?, 'pending', 0)")
        .bind(track_id)
        .execute(pool)
        .await
        .unwrap();
    track_id
}

/// status, attempts, retry time, claim owner, claim token, manual lock.
async fn identification_row(
    pool: &db::DbPool,
    track_id: i64,
) -> (String, i64, Option<String>, Option<i64>, i64, i64) {
    sqlx::query_as(
        "SELECT status, attempts, next_attempt_at, claim_job_id, claim_token, locked \
         FROM track_identification WHERE track_id = ?",
    )
    .bind(track_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The full `save_result` argument list minus the track id/attempts/version.
async fn save_result_ok(
    pool: &db::DbPool,
    track_id: i64,
    job_id: i64,
    claim_token: i64,
    attempts: i64,
    version: i64,
) -> bool {
    repo::analysis::save_result(
        pool,
        track_id,
        job_id,
        claim_token,
        attempts,
        version,
        200_000,
        Some(120.0),
        0.9,
        Some(0),
        Some(0),
        0.5,
        0.6,
        0.5,
        0.5,
        0.4,
        0.3,
        Some(-9.0),
        Some(-1.0),
        Some(-14.5),
        Some(-1.2),
        Some(6.0),
        800.0,
        0.2,
        1.5,
        "pop",
        "[\"warm\"]",
        "[]",
    )
    .await
    .unwrap()
}

async fn analysis_row(
    pool: &db::DbPool,
    track_id: i64,
) -> (String, i64, i64, Option<String>, Option<f64>) {
    sqlx::query_as(
        "SELECT status, version, attempts, next_attempt_at, bpm FROM track_analysis WHERE track_id = ?",
    )
    .bind(track_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Two workers claim from the same queue: each track goes out exactly once,
/// `attempts` is bumped by the claim, and an empty queue yields `None`.
#[tokio::test]
async fn claim_next_hands_each_track_out_once() {
    let pool = pool().await;
    let t1 = add_queued_track(&pool, "Один").await;
    let t2 = add_queued_track(&pool, "Два").await;
    let job = repo::analysis::create_job(&pool, "manual", 2).await.unwrap();

    let first = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().expect("t1");
    assert_eq!(first.attempts, 1, "claim bumps attempts");
    assert_eq!(first.job_id, job.id);
    assert_eq!(first.claim_token, 1);
    let second = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().expect("t2");
    assert_ne!(second.track_id, first.track_id, "the same track went out twice");
    assert!(repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().is_none(), "queue must drain");

    for id in [t1, t2] {
        let (status, _, attempts, _, _) = analysis_row(&pool, id).await;
        assert_eq!(status, "running");
        assert_eq!(attempts, 1);
    }
}

/// A worker whose claim was reset and re-claimed by someone else (cancel,
/// restart) must not land its late result: `save_*` reports `false` and the
/// row keeps the fresh claim's state.
#[tokio::test]
async fn stale_workers_cannot_write_results() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Трек").await;
    let job_a = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();

    // Worker A claims (attempts → 1, token → 1)…
    let claim_a = repo::analysis::claim_next(&pool, job_a.id, 1).await.unwrap().unwrap();
    assert_eq!(claim_a.attempts, 1);

    // Cancel A and reset only A's claim. Force re-queueing resets attempts to
    // zero, so B's new claim has the same attempt number as A's old claim.
    repo::analysis::set_status(&pool, job_a.id, "canceled").await.unwrap();
    repo::analysis::reset_running_for_job(&pool, job_a.id).await.unwrap();
    repo::analysis::queue_tracks(&pool, &[id], true, 1).await.unwrap();
    let job_b = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    let claim_b = repo::analysis::claim_next(&pool, job_b.id, 1).await.unwrap().unwrap();
    assert_eq!(claim_b.attempts, claim_a.attempts);
    assert_ne!(claim_b.claim_token, claim_a.claim_token);

    // A canceled job cannot claim, and its late result is dropped even though
    // the attempt number matches B's fresh claim.
    assert!(repo::analysis::claim_next(&pool, job_a.id, 1).await.unwrap().is_none());
    assert!(!save_result_ok(&pool, id, job_a.id, claim_a.claim_token, claim_a.attempts, 1).await);
    let (status, _, attempts, _, bpm) = analysis_row(&pool, id).await;
    assert_eq!(status, "running", "stale save must not touch the row");
    assert_eq!(attempts, claim_b.attempts);
    assert!(bpm.is_none());
    assert!(!repo::analysis::save_skipped(&pool, id, job_a.id, claim_a.claim_token, claim_a.attempts, 1, "codec").await.unwrap());
    assert!(!repo::analysis::save_failed(&pool, id, job_a.id, claim_a.claim_token, claim_a.attempts, "boom").await.unwrap());

    // The current claim lands fine.
    assert!(save_result_ok(&pool, id, job_b.id, claim_b.claim_token, claim_b.attempts, 1).await);
    let (status, version, _, _, bpm) = analysis_row(&pool, id).await;
    assert_eq!(status, "done");
    assert_eq!(version, 1);
    assert_eq!(bpm, Some(120.0));

    // A finished row accepts nothing more.
    assert!(!repo::analysis::save_skipped(&pool, id, job_b.id, claim_b.claim_token, claim_b.attempts, 1, "codec").await.unwrap());
    assert!(!repo::analysis::save_failed(&pool, id, job_b.id, claim_b.claim_token, claim_b.attempts, "boom").await.unwrap());
}

/// Failed attempts walk the ladder 1 min → 10 min, then the third failure is
/// terminally `failed` and the track is never claimed again.
#[tokio::test]
async fn save_failed_walks_the_retry_ladder() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Трек").await;
    let job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();

    let next_in_secs = || {
        let pool = pool.clone();
        async move {
            let (_, _, _, next, _): (String, i64, i64, Option<String>, Option<f64>) =
                analysis_row(&pool, id).await;
            let next = next.expect("retry delay must be scheduled");
            let dt = chrono::DateTime::parse_from_rfc3339(&next).unwrap();
            dt.timestamp() - chrono::Utc::now().timestamp()
        }
    };

    // The first two failures return to pending with 1 min and 10 min.
    for (index, expected) in [60, 600].into_iter().enumerate() {
        let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
        assert_eq!(claim.attempts, index as i64 + 1);
        assert!(repo::analysis::save_failed(
            &pool,
            id,
            job.id,
            claim.claim_token,
            claim.attempts,
            "decode",
        )
        .await
        .unwrap());
        let (status, _, _, _, _) = analysis_row(&pool, id).await;
        assert_eq!(status, "pending");
        let secs = next_in_secs().await;
        assert!((expected - 5..=expected + 5).contains(&secs), "delay {secs}s, expected ~{expected}s");

        // Simulate that the retry delay has elapsed.
        sqlx::query("UPDATE track_analysis SET next_attempt_at = NULL WHERE track_id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }

    // The third failure is terminal and cannot be claimed again.
    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(claim.attempts, 3);
    assert!(repo::analysis::save_failed(
        &pool,
        id,
        job.id,
        claim.claim_token,
        claim.attempts,
        "decode",
    )
    .await
    .unwrap());
    let (status, _, _, next, _) = analysis_row(&pool, id).await;
    assert_eq!(status, "failed");
    assert!(next.is_none());
    assert!(repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().is_none());

    // A stale token/attempt number cannot overwrite the terminal row.
    assert!(!repo::analysis::save_failed(&pool, id, job.id, claim.claim_token + 1, claim.attempts, "clobber").await.unwrap());
}

/// `claim_next` skips locked rows, rows whose retry delay has not elapsed and
/// rows already at the target version; never-tried tracks go first.
#[tokio::test]
async fn claim_next_respects_locks_delays_and_version() {
    let pool = pool().await;
    let locked = add_queued_track(&pool, "Locked").await;
    let delayed = add_queued_track(&pool, "Delayed").await;
    let current = add_queued_track(&pool, "Current").await;
    let fresh = add_queued_track(&pool, "Fresh").await;
    let retried = add_queued_track(&pool, "Retried").await;
    let job = repo::analysis::create_job(&pool, "manual", 5).await.unwrap();

    sqlx::query("UPDATE track_analysis SET locked = 1 WHERE track_id = ?")
        .bind(locked)
        .execute(&pool)
        .await
        .unwrap();
    let future = (Utc::now() + chrono::Duration::hours(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE track_analysis SET next_attempt_at = ? WHERE track_id = ?")
        .bind(future)
        .bind(delayed)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_analysis SET version = 1 WHERE track_id = ?")
        .bind(current)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_analysis SET attempts = 2 WHERE track_id = ?")
        .bind(retried)
        .execute(&pool)
        .await
        .unwrap();

    // Never-tried `fresh` goes before the twice-retried `retried`.
    assert_eq!(repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap().track_id, fresh);
    assert_eq!(repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap().track_id, retried);
    assert!(repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().is_none());

    // Locked / delayed / current-version rows stay untouched.
    for id in [locked, delayed, current] {
        let (status, _, _, _, _) = analysis_row(&pool, id).await;
        assert_eq!(status, "pending", "track {id} must not be claimed");
    }
}

/// `queue_tracks`: without `force` only outdated/failed tracks are re-queued,
/// with `force` everything but `locked` rows is reset to version 0.
#[tokio::test]
async fn queue_tracks_force_semantics() {
    let pool = pool().await;
    let done = add_queued_track(&pool, "Done").await;
    let locked = add_queued_track(&pool, "Locked").await;
    let failed = add_queued_track(&pool, "Failed").await;
    add_queued_track(&pool, "Outdated").await;

    sqlx::query("UPDATE track_analysis SET status = 'done', version = 1 WHERE track_id IN (?, ?)")
        .bind(done)
        .bind(locked)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_analysis SET status = 'failed' WHERE track_id = ?")
        .bind(failed)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_analysis SET locked = 1 WHERE track_id = ?")
        .bind(locked)
        .execute(&pool)
        .await
        .unwrap();

    // No force: current-version `done` stays, `failed` comes back…
    assert_eq!(repo::analysis::queue_tracks(&pool, &[done], false, 1).await.unwrap(), 0);
    assert_eq!(repo::analysis::queue_tracks(&pool, &[failed], false, 1).await.unwrap(), 1);
    // …and the whole-library sweep only touches outdated rows. `failed` also
    // matches here: its version is still outdated (only `force` resets it).
    assert_eq!(repo::analysis::queue_tracks(&pool, &[], false, 1).await.unwrap(), 2);

    let (status, version, _, _, _) = analysis_row(&pool, done).await;
    assert_eq!((status.as_str(), version), ("done", 1), "non-force must not reset done tracks");
    let (status, _, attempts, _, _) = analysis_row(&pool, failed).await;
    assert_eq!(status, "pending");
    assert_eq!(attempts, 0);

    // Force: resets version, but never locked rows.
    assert_eq!(repo::analysis::queue_tracks(&pool, &[done, locked], true, 1).await.unwrap(), 1);
    let (status, version, _, _, _) = analysis_row(&pool, done).await;
    assert_eq!((status.as_str(), version), ("pending", 0));
    let (status, version, _, _, _) = analysis_row(&pool, locked).await;
    assert_eq!((status.as_str(), version), ("done", 1), "locked rows are never re-queued");
}

/// A canceled job is frozen: a worker finishing its in-flight track must not
/// push the counters past the cancel point.
#[tokio::test]
async fn update_job_is_frozen_after_cancel() {
    let pool = pool().await;
    let job = repo::analysis::create_job(&pool, "manual", 10).await.unwrap();

    repo::analysis::update_job(&pool, job.id, Some("Трек"), JobOutcome::Analyzed).await.unwrap();
    repo::analysis::update_job(&pool, job.id, Some("Трек"), JobOutcome::Skipped).await.unwrap();
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.analyzed, job.skipped), (2, 1, 1));

    repo::analysis::set_status(&pool, job.id, "canceled").await.unwrap();
    repo::analysis::update_job(&pool, job.id, None, JobOutcome::Failed).await.unwrap();
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!(job.status, "canceled");
    assert_eq!((job.processed, job.failed), (2, 0), "counters must stay frozen");
}

/// A live claim is not reset by force re-queueing, and every outcome respects
/// the manual lock. Recovery also leaves locked rows untouched.
#[tokio::test]
async fn live_and_locked_claims_are_not_clobbered() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Трек").await;
    let job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();

    assert_eq!(repo::analysis::queue_tracks(&pool, &[id], true, 1).await.unwrap(), 0);
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM track_analysis WHERE track_id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "running", "re-queueing must not reset a live claim");

    sqlx::query("UPDATE track_analysis SET locked = 1 WHERE track_id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!save_result_ok(&pool, id, job.id, claim.claim_token, claim.attempts, 1).await);
    assert!(!repo::analysis::save_skipped(&pool, id, job.id, claim.claim_token, claim.attempts, 1, "codec").await.unwrap());
    assert!(!repo::analysis::save_failed(&pool, id, job.id, claim.claim_token, claim.attempts, "boom").await.unwrap());

    repo::analysis::reset_running_tracks(&pool).await.unwrap();
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM track_analysis WHERE track_id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "running", "locked rows are not reset by recovery");
}

/// A new claim gets a new token even if force re-queueing reset attempts to the
/// same value. This is the same-job stale-worker case, not just a different-job
/// cancellation case.
#[tokio::test]
async fn reclaimed_row_cannot_reuse_an_old_claim_token() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Трек").await;
    let job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    let old = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();

    repo::analysis::reset_running_tracks(&pool).await.unwrap();
    repo::analysis::queue_tracks(&pool, &[id], true, 1).await.unwrap();
    let fresh = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(fresh.attempts, old.attempts);
    assert_ne!(fresh.claim_token, old.claim_token);

    assert!(!save_result_ok(&pool, id, job.id, old.claim_token, old.attempts, 1).await);
    assert!(save_result_ok(&pool, id, job.id, fresh.claim_token, fresh.attempts, 1).await);
}

/// Retries remain backlog rather than processed tracks. The job total is
/// `processed + backlog`, and newly queued rows are added only once.
#[tokio::test]
async fn retry_and_new_backlog_keep_job_total_consistent() {
    let pool = pool().await;
    let first = add_queued_track(&pool, "Первый").await;
    let job = repo::analysis::create_job(&pool, "manual", 99).await.unwrap();
    assert_eq!(job.total, 1, "creation must use the actual backlog, not a stale total");

    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(claim.track_id, first);
    assert!(repo::analysis::save_failed(&pool, first, job.id, claim.claim_token, claim.attempts, "decode").await.unwrap());
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.total, job.failed), (0, 1, 0));

    sqlx::query("UPDATE track_analysis SET next_attempt_at = NULL WHERE track_id = ?")
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert!(save_result_ok(&pool, first, job.id, claim.claim_token, claim.attempts, 1).await);
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.total, job.analyzed), (1, 1, 1));

    add_queued_track(&pool, "Второй").await;
    repo::analysis::refresh_job_total(&pool, job.id).await.unwrap();
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.total), (1, 2), "new backlog must not be double-counted");

    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert!(repo::analysis::save_skipped(&pool, first + 1, job.id, claim.claim_token, claim.attempts, 1, "codec").await.unwrap());
    let job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.total, job.skipped), (2, 2, 1));
}

/// CODE_REVIEW №9: `JobOutcome::Nothing` («трек уже размечен») — это
/// обработанный трек, а не пропуск: `processed` растёт, `skipped` нет.
#[tokio::test]
async fn identification_nothing_counts_as_processed_not_skipped() {
    let pool = pool().await;
    let job = repo::identification::create_job(&pool, "manual", 0).await.unwrap();

    repo::identification::update_job(&pool, job.id, Some("Трек"), repo::identification::JobOutcome::Nothing)
        .await
        .unwrap();
    let job = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.skipped), (1, 0));

    // А обычный пропуск по-прежнему идёт в `skipped`.
    repo::identification::update_job(&pool, job.id, None, repo::identification::JobOutcome::Skipped)
        .await
        .unwrap();
    let job = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.skipped), (2, 1));
}

/// CODE_REVIEW №10: пока есть backlog (в том числе новая строка, появившаяся
/// параллельно с завершением), `finish_if_drained` не сбрасывает `running` —
/// захваченный воркером трек не теряет состояние.
#[tokio::test]
async fn finish_if_drained_never_clobbers_a_live_running_claim() {
    // Анализ.
    let pool = pool().await;
    let t1 = add_queued_track(&pool, "А1").await;
    let t2 = add_queued_track(&pool, "А2").await;
    let analysis_job = repo::analysis::create_job(&pool, "manual", 2).await.unwrap();
    let claim = repo::analysis::claim_next(&pool, analysis_job.id, 1).await.unwrap().expect("т1");
    assert_eq!(claim.track_id, t1);

    assert!(!repo::analysis::finish_if_drained(&pool, analysis_job.id).await.unwrap());
    let (status,): (String,) =
        sqlx::query_as("SELECT status FROM track_analysis WHERE track_id = ?").bind(t1).fetch_one(&pool).await.unwrap();
    assert_eq!(status, "running", "взятый воркером трек не должен терять claim");

    // Идентификация: то же поведение на `track_identification`.
    for t in [t1, t2] {
        sqlx::query("INSERT INTO track_identification (track_id, status, version) VALUES (?, 'pending', 0)")
            .bind(t)
            .execute(&pool)
            .await
            .unwrap();
    }
    let identification_job = repo::identification::create_job(&pool, "manual", 2).await.unwrap();
    let claim = repo::identification::claim_next(&pool, identification_job.id, 1)
        .await
        .unwrap()
        .expect("t1");
    assert!(!repo::identification::finish_if_drained(&pool, identification_job.id).await.unwrap());
    let (status,): (String,) = sqlx::query_as("SELECT status FROM track_identification WHERE track_id = ?")
        .bind(claim.track_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "running");

    // Очередь опустошена: задание действительно завершается, `running` не
    // остаётся виси вечно.
    sqlx::query("UPDATE track_analysis SET status = 'done'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_identification SET status = 'done'")
        .execute(&pool)
        .await
        .unwrap();
    // The test moved the rows directly to terminal states, so account for both
    // outcomes explicitly before expecting the job's counter invariant to hold.
    for _ in 0..2 {
        repo::analysis::update_job(
            &pool,
            analysis_job.id,
            None,
            JobOutcome::Analyzed,
        )
        .await
        .unwrap();
        repo::identification::update_job(
            &pool,
            identification_job.id,
            None,
            repo::identification::JobOutcome::Nothing,
        )
        .await
        .unwrap();
    }
    assert!(repo::analysis::finish_if_drained(&pool, analysis_job.id).await.unwrap());
    let job = repo::analysis::get_job(&pool, analysis_job.id).await.unwrap();
    assert_eq!(job.status, "done");
    assert!(repo::identification::finish_if_drained(&pool, identification_job.id).await.unwrap());
}

/// CODE_REVIEW №14: `requeue_unavailable` увеличивает `total` активного
/// задания — контракт `processed <= total` сохраняется.
#[tokio::test]
async fn requeue_unavailable_grows_active_job_total() {
    let pool = pool().await;
    let t1 = add_queued_track(&pool, "Р1").await;
    let t2 = add_queued_track(&pool, "Р2").await;
    for t in [t1, t2] {
        sqlx::query("INSERT INTO track_identification (track_id, status, version, error) VALUES (?, 'skipped', 0, 'no_key')")
            .bind(t)
            .execute(&pool)
            .await
            .unwrap();
    }

    let job = repo::identification::create_job(&pool, "manual", 0).await.unwrap();

    let requeued = repo::identification::requeue_unavailable(&pool).await.unwrap();
    assert_eq!(requeued, 2);
    let job = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((job.processed, job.total), (0, 2), "`total` вырос на число re-queue");

    // Нет skipped-строк — `total` не меняется.
    let requeued = repo::identification::requeue_unavailable(&pool).await.unwrap();
    assert_eq!(requeued, 0);
    let job = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!(job.total, 2);
}

/// Identification uses the same per-row generation token. Re-queueing can reset
/// `attempts`, so an active-job `EXISTS` check alone cannot reject a stale worker.
#[tokio::test]
async fn identification_reclaimed_row_cannot_reuse_old_token() {
    let pool = pool().await;
    let id = add_identification_track(&pool, "Трек").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    let old = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();

    repo::identification::reset_running_for_job(&pool, job.id).await.unwrap();
    repo::identification::queue_tracks(&pool, &[id], true, false, false, 1)
        .await
        .unwrap();
    let fresh = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(fresh.attempts, old.attempts);
    assert_ne!(fresh.claim_token, old.claim_token);

    let result = server::identification::providers::LookupResult::default();
    assert!(!repo::identification::save_result(
        &pool,
        id,
        job.id,
        old.claim_token,
        old.attempts,
        1,
        &result,
        "done",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_done_empty(
        &pool,
        id,
        job.id,
        old.claim_token,
        old.attempts,
        1,
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_skipped(
        &pool,
        id,
        job.id,
        old.claim_token,
        old.attempts,
        1,
        "codec",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_failed(
        &pool,
        id,
        job.id,
        old.claim_token,
        old.attempts,
        "boom",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_fingerprint(
        &pool,
        id,
        job.id,
        old.claim_token,
        old.attempts,
        "fp",
        "hash",
        1,
        200,
    )
    .await
    .unwrap());

    let (status, _, _, owner, _, _) = identification_row(&pool, id).await;
    assert_eq!(status, "running");
    assert_eq!(owner, Some(job.id), "a stale save must not touch the fresh claim");
    assert!(repo::identification::save_done_empty(
        &pool,
        id,
        job.id,
        fresh.claim_token,
        fresh.attempts,
        1,
    )
    .await
    .unwrap());
    let (status, _, _, owner, _, _) = identification_row(&pool, id).await;
    assert_eq!(status, "done");
    assert_eq!(owner, None);
}

/// Cancellation is atomic and job-scoped: it resets only the canceled job's
/// unlocked claims and cannot reset a newer job's live claim.
#[tokio::test]
async fn identification_cancel_preserves_newer_job_claim() {
    let pool = pool().await;
    let t1 = add_identification_track(&pool, "Первый").await;
    let t2 = add_identification_track(&pool, "Второй").await;
    let job_a = repo::identification::create_job(&pool, "manual", 2).await.unwrap();
    let claim_a = repo::identification::claim_next(&pool, job_a.id, 1).await.unwrap().unwrap();
    assert_eq!(claim_a.track_id, t1);

    // Simulate competing repository jobs to verify the owner predicate. The
    // manager normally keeps one active job, but recovery must still be safe if
    // an older worker survives into a newer job's ownership generation.
    let job_b: (i64,) = sqlx::query_as(
        "INSERT INTO identification_jobs (\"trigger\", status, total, started_at) \
         VALUES ('manual', 'running', 2, ?) RETURNING id",
    )
    .bind(models::now_rfc3339())
    .fetch_one(&pool)
    .await
    .unwrap();
    let claim_b = repo::identification::claim_next(&pool, job_b.0, 1).await.unwrap().unwrap();
    assert_eq!(claim_b.track_id, t2);

    assert!(repo::identification::cancel_job(&pool, job_a.id).await.unwrap());
    let (status, _, _, owner, _, _) = identification_row(&pool, t1).await;
    assert_eq!((status.as_str(), owner), ("pending", None));
    let (status, _, _, owner, _, _) = identification_row(&pool, t2).await;
    assert_eq!((status.as_str(), owner), ("running", Some(job_b.0)));

    assert!(!repo::identification::save_done_empty(
        &pool,
        t1,
        job_a.id,
        claim_a.claim_token,
        claim_a.attempts,
        1,
    )
    .await
    .unwrap());
    repo::identification::update_job(
        &pool,
        job_a.id,
        None,
        repo::identification::JobOutcome::Failed,
    )
    .await
    .unwrap();
    let old_job = repo::identification::get_job(&pool, job_a.id).await.unwrap();
    assert_eq!((old_job.status.as_str(), old_job.processed, old_job.failed), ("canceled", 0, 0));

    assert!(repo::identification::save_done_empty(
        &pool,
        t2,
        job_b.0,
        claim_b.claim_token,
        claim_b.attempts,
        1,
    )
    .await
    .unwrap());
    let new_job = repo::identification::get_job(&pool, job_b.0).await.unwrap();
    assert_eq!((new_job.processed, new_job.total), (1, 2));
}

/// Identification retries use 60 s then 600 s, the third failure is terminal,
/// and retries/new pending rows keep `total = processed + backlog`.
#[tokio::test]
async fn identification_retry_and_backlog_totals() {
    let pool = pool().await;
    let first = add_identification_track(&pool, "Первый").await;
    let job = repo::identification::create_job(&pool, "manual", 99).await.unwrap();
    assert_eq!(job.total, 1, "creation must use the actual backlog, not a stale total");

    for (index, expected) in [60, 600].into_iter().enumerate() {
        let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
        assert_eq!(claim.attempts, index as i64 + 1);
        assert!(repo::identification::save_failed(
            &pool,
            first,
            job.id,
            claim.claim_token,
            claim.attempts,
            "decode",
        )
        .await
        .unwrap());
        let (status, _, next, _, _, _) = identification_row(&pool, first).await;
        assert_eq!(status, "pending");
        let next = next.expect("retry delay must be scheduled");
        let delay = chrono::DateTime::parse_from_rfc3339(&next).unwrap().timestamp()
            - chrono::Utc::now().timestamp();
        assert!((expected - 5..=expected + 5).contains(&delay));
        let current = repo::identification::get_job(&pool, job.id).await.unwrap();
        assert_eq!((current.processed, current.total, current.failed), (0, 1, 0));

        sqlx::query("UPDATE track_identification SET next_attempt_at = NULL WHERE track_id = ?")
            .bind(first)
            .execute(&pool)
            .await
            .unwrap();
    }

    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(claim.attempts, 3);
    assert!(repo::identification::save_failed(
        &pool,
        first,
        job.id,
        claim.claim_token,
        claim.attempts,
        "decode",
    )
    .await
    .unwrap());
    let (status, _, next, _, _, _) = identification_row(&pool, first).await;
    assert_eq!((status.as_str(), next), ("failed", None));
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total, current.failed), (1, 1, 1));
    assert!(!repo::identification::save_failed(
        &pool,
        first,
        job.id,
        claim.claim_token + 1,
        claim.attempts,
        "clobber",
    )
    .await
    .unwrap());

    let second = add_identification_track(&pool, "Второй").await;
    repo::identification::refresh_job_total(&pool, job.id).await.unwrap();
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total), (1, 2));

    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_eq!(claim.track_id, second);
    assert!(repo::identification::save_skipped(
        &pool,
        second,
        job.id,
        claim.claim_token,
        claim.attempts,
        1,
        "codec",
    )
    .await
    .unwrap());
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total, current.skipped), (2, 2, 1));
    assert!(repo::identification::finish_if_drained(&pool, job.id).await.unwrap());
    assert_eq!(repo::identification::get_job(&pool, job.id).await.unwrap().status, "done");
}

/// Re-queueing cannot reset a live identification claim, and manual locks make
/// every outcome and recovery leave that row authoritative.
#[tokio::test]
async fn identification_locked_and_live_claims_are_not_clobbered() {
    let pool = pool().await;
    let id = add_identification_track(&pool, "Трек").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();

    assert_eq!(
        repo::identification::queue_tracks(&pool, &[id], true, false, false, 1)
            .await
            .unwrap(),
        0
    );
    let (status, _, _, owner, _, _) = identification_row(&pool, id).await;
    assert_eq!((status.as_str(), owner), ("running", Some(job.id)));

    sqlx::query("UPDATE track_identification SET locked = 1 WHERE track_id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let result = server::identification::providers::LookupResult::default();
    assert!(!repo::identification::save_result(
        &pool, id, job.id, claim.claim_token, claim.attempts, 1, &result, "done",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_done_empty(
        &pool, id, job.id, claim.claim_token, claim.attempts, 1,
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_skipped(
        &pool, id, job.id, claim.claim_token, claim.attempts, 1, "codec",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_failed(
        &pool, id, job.id, claim.claim_token, claim.attempts, "boom",
    )
    .await
    .unwrap());
    assert!(!repo::identification::save_fingerprint(
        &pool, id, job.id, claim.claim_token, claim.attempts, "fp", "hash", 1, 200,
    )
    .await
    .unwrap());

    repo::identification::reset_running_for_job(&pool, job.id).await.unwrap();
    repo::identification::reset_running(&pool).await.unwrap();
    let (status, _, _, _, _, locked) = identification_row(&pool, id).await;
    assert_eq!((status.as_str(), locked), ("running", 1));
}

/// `mark_played` records the listener's local-time context and the shared
/// `TimeBucket` boundaries (CODE_REVIEW №15).
#[tokio::test]
async fn mark_played_records_local_time_context() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Трек").await;

    let ctx = server::repo::history::PlayContext {
        smart_key: Some("focus".to_string()),
        source: Some("smart".to_string()),
        local_hour: Some(3),
        local_weekday: Some(5),
    };
    repo::history::mark_played(&pool, id, None, &ctx).await.unwrap();
    repo::history::mark_played(
        &pool,
        id,
        None,
        &server::repo::history::PlayContext {
            smart_key: None,
            source: Some("library".to_string()),
            local_hour: Some(14),
            local_weekday: Some(1),
        },
    )
    .await
    .unwrap();

    type PlayRow = (i64, Option<String>, Option<String>, Option<String>);
    let rows: Vec<PlayRow> = sqlx::query_as(
        "SELECT local_hour, time_bucket, smart_key, source FROM play_history ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    // Hour 3 → night, hour 14 → day: the same mapping generation uses.
    assert_eq!(
        rows[0],
        (3, Some("night".to_string()), Some("focus".to_string()), Some("smart".to_string()))
    );
    assert_eq!(rows[1], (14, Some("day".to_string()), None, Some("library".to_string())));
    assert_eq!(
        server::smart::context::TimeBucket::from_hour(3),
        server::smart::context::TimeBucket::Night
    );

    // The counter and timestamp on the track itself.
    let (plays, last): (i64, Option<String>) =
        sqlx::query_as("SELECT play_count, last_played_at FROM tracks WHERE id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(plays, 2);
    assert!(last.is_some());

    // A missing track is a 404, not a panic.
    let missing = server::repo::history::mark_played(
        &pool,
        999_999,
        None,
        &server::repo::history::PlayContext {
            smart_key: None,
            source: None,
            local_hour: None,
            local_weekday: None,
        },
    )
    .await;
    assert!(matches!(missing, Err(server::error::AppError::NotFound(_))));
}

/// The metadata fallback keeps the shared duration bounds: 30 s … 1 h.
#[tokio::test]
async fn fallback_candidates_enforce_duration_bounds() {
    let pool = pool().await;
    for (title, ms) in [
        ("Слишком короткий", 29_999),
        ("Нормальный низ", 30_000),
        ("Нормальный верх", 3_600_000),
        ("Слишком длинный", 3_600_001),
    ] {
        sqlx::query("INSERT OR IGNORE INTO artists (name) VALUES ('Артист')")
            .execute(&pool)
            .await
            .unwrap();
        let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
            .fetch_one(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tracks (artist_id, title, duration_ms, path, file_hash, added_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(artist_id.0)
        .bind(title)
        .bind(ms)
        .bind(format!("media/{title}.mp3"))
        .bind(format!("hash-{title}"))
        .bind(models::now_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
    }

    let candidates = repo::smart::fallback_candidates(&pool, "day").await.unwrap();
    let titles: Vec<&str> = candidates.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, vec!["Нормальный низ", "Нормальный верх"]);

    // The capped COUNT twin agrees with the rows themselves.
    let count = repo::smart::fallback_count(&pool, "day", 10).await.unwrap();
    assert_eq!(count, 2);
}

/// Two terminal workers and a drain may run concurrently. The row save and the
/// job counter are one write transaction, so a drain cannot finish between them.
#[tokio::test]
async fn concurrent_terminal_saves_and_drain_keep_analysis_counters_atomic() {
    let pool = pool().await;
    let t1 = add_queued_track(&pool, "Concurrent 1").await;
    let t2 = add_queued_track(&pool, "Concurrent 2").await;
    let job = repo::analysis::create_job(&pool, "manual", 2).await.unwrap();
    let c1 = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    let c2 = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_ne!(c1.track_id, c2.track_id);

    let (saved1, saved2, drained) = tokio::join!(
        save_result_ok(&pool, t1, job.id, c1.claim_token, c1.attempts, 1),
        save_result_ok(&pool, t2, job.id, c2.claim_token, c2.attempts, 1),
        repo::analysis::finish_if_drained(&pool, job.id),
    );
    let drained = drained.unwrap();
    assert!(saved1 && saved2);

    let current = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total, current.analyzed), (2, 2, 2));
    assert_eq!(repo::analysis::backlog_count(&pool).await.unwrap(), 0);
    // If the concurrent drain did not finish the job, the next worker's drain
    // finishes it. If it already finished the job, the follow-up is a no-op.
    if !drained {
        assert!(repo::analysis::finish_if_drained(&pool, job.id).await.unwrap());
    }
    assert_eq!(repo::analysis::get_job(&pool, job.id).await.unwrap().status, "done");
    assert!(!drained || current.status == "done");
}

/// The same atomic save/drain invariant applies to identification.
#[tokio::test]
async fn concurrent_identification_saves_and_drain_keep_counters_atomic() {
    let pool = pool().await;
    let t1 = add_identification_track(&pool, "ID 1").await;
    let t2 = add_identification_track(&pool, "ID 2").await;
    let job = repo::identification::create_job(&pool, "manual", 2).await.unwrap();
    let c1 = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    let c2 = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();

    let (saved1, saved2, drained) = tokio::join!(
        repo::identification::save_done_empty(&pool, t1, job.id, c1.claim_token, c1.attempts, 1),
        repo::identification::save_done_empty(&pool, t2, job.id, c2.claim_token, c2.attempts, 1),
        repo::identification::finish_if_drained(&pool, job.id),
    );
    let saved1 = saved1.unwrap();
    let saved2 = saved2.unwrap();
    let drained = drained.unwrap();
    assert!(saved1 && saved2);
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total), (2, 2));
    assert_eq!(repo::identification::backlog_count(&pool).await.unwrap(), 0);
    if !drained {
        assert!(repo::identification::finish_if_drained(&pool, job.id).await.unwrap());
    }
    assert_eq!(repo::identification::get_job(&pool, job.id).await.unwrap().status, "done");
    assert!(!drained || current.status == "done");
}

/// Start and drain are atomic with queueing. Depending on which write wins, the
/// old job is either finished and replaced, or remains active with the new backlog.
#[tokio::test]
async fn analysis_start_and_drain_preserve_new_backlog() {
    let pool = pool().await;
    let old = add_queued_track(&pool, "Old").await;
    let job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert!(save_result_ok(&pool, old, job.id, claim.claim_token, claim.attempts, 1).await);

    let new = add_queued_track(&pool, "New").await;
    sqlx::query("UPDATE track_analysis SET status = 'done', version = 1 WHERE track_id = ?")
        .bind(new)
        .execute(&pool)
        .await
        .unwrap();

    let new_ids = [new];
    let (drained, started) = tokio::join!(
        repo::analysis::finish_if_drained(&pool, job.id),
        repo::analysis::start_job(&pool, "manual", &new_ids, true, 1),
    );
    let drained = drained.unwrap();
    let started = started.unwrap();
    let old_job = repo::analysis::get_job(&pool, job.id).await.unwrap();
    let backlog = repo::analysis::backlog_count(&pool).await.unwrap();
    assert_eq!(backlog, 1);
    assert_eq!(started.processed + backlog, started.total);
    if drained {
        assert_eq!(old_job.status, "done");
        assert_ne!(started.id, job.id);
        assert!(started.is_active());
        assert_eq!(started.total, 1);
    } else {
        assert!(old_job.is_active());
        assert_eq!(started.id, job.id);
        assert_eq!(started.total, 2);
    }
}

/// Identification has the same start-versus-drain race.
#[tokio::test]
async fn identification_start_and_drain_preserve_new_backlog() {
    let pool = pool().await;
    let old = add_identification_track(&pool, "Old ID").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert!(repo::identification::save_done_empty(&pool, old, job.id, claim.claim_token, claim.attempts, 1)
        .await
        .unwrap());

    let new = add_identification_track(&pool, "New ID").await;
    sqlx::query("UPDATE track_identification SET status = 'done', version = 1 WHERE track_id = ?")
        .bind(new)
        .execute(&pool)
        .await
        .unwrap();

    let new_ids = [new];
    let (drained, started) = tokio::join!(
        repo::identification::finish_if_drained(&pool, job.id),
        repo::identification::start_job(&pool, "manual", &new_ids, true, false, false, 1),
    );
    let drained = drained.unwrap();
    let started = started.unwrap();
    let old_job = repo::identification::get_job(&pool, job.id).await.unwrap();
    let backlog = repo::identification::backlog_count(&pool).await.unwrap();
    assert_eq!(backlog, 1);
    assert_eq!(started.processed + backlog, started.total);
    if drained {
        assert_eq!(old_job.status, "done");
        assert_ne!(started.id, job.id);
        assert!(started.is_active());
        assert_eq!(started.total, 1);
    } else {
        assert!(old_job.is_active());
        assert_eq!(started.id, job.id);
        assert_eq!(started.total, 2);
    }
}

/// Manual feature edits, rejection, and locking cannot overwrite a live claim.
#[tokio::test]
async fn manual_mutations_reject_live_claims() {
    let pool = pool().await;
    let analysis_id = add_queued_track(&pool, "Analysis live").await;
    let analysis_job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    repo::analysis::claim_next(&pool, analysis_job.id, 1).await.unwrap().unwrap();
    let patch = models::TrackFeaturesPatch {
        bpm: Some(99.0),
        energy: None,
        valence: None,
        danceability: None,
        acousticness: None,
        instrumentalness: None,
        genre_family: None,
        mood_tags: None,
        activity_tags: None,
        locked: None,
    };
    assert!(repo::analysis::patch_features(&pool, analysis_id, &patch).await.is_err());
    let (status, _, _, _, bpm) = analysis_row(&pool, analysis_id).await;
    assert_eq!((status.as_str(), bpm), ("running", None));

    let id = add_identification_track(&pool, "Identification live").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert!(repo::identification::set_lock(&pool, id, true).await.is_err());
    assert!(repo::identification::reject_track(&pool, id).await.is_err());
    let (status, _, _, owner, _, locked) = identification_row(&pool, id).await;
    assert_eq!((status.as_str(), owner, locked), ("running", Some(job.id), 0));
    assert_eq!(claim.attempts, 1);
}

/// Locking the last pending row refreshes the active job instead of leaving a
/// stale total that can never satisfy `processed = total`.
#[tokio::test]
async fn locking_last_pending_row_refreshes_job_total() {
    let pool = pool().await;
    let id = add_identification_track(&pool, "Only pending").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    assert_eq!(job.total, 1);
    repo::identification::set_lock(&pool, id, true).await.unwrap();
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.total), (0, 0));
    assert_eq!(repo::identification::backlog_count(&pool).await.unwrap(), 0);
    assert!(repo::identification::finish_if_drained(&pool, job.id).await.unwrap());

    repo::identification::set_lock(&pool, id, false).await.unwrap();
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!(current.status, "done", "a done job is frozen; unlocking must not revive it");
}

/// Deleting a pending track cascades its queue rows; both active jobs must
/// recompute `total` from the remaining backlog so a drain can still finish.
#[tokio::test]
async fn deleting_pending_tracks_refreshes_active_job_totals() {
    let pool = pool().await;
    let first = add_identification_track(&pool, "Delete pending 1").await;
    let second = add_identification_track(&pool, "Delete pending 2").await;
    let analysis_job = repo::analysis::create_job(&pool, "manual", 0).await.unwrap();
    let identification_job = repo::identification::create_job(&pool, "manual", 0).await.unwrap();
    assert_eq!((analysis_job.total, identification_job.total), (2, 2));

    repo::library::delete_track(&pool, first).await.unwrap();
    let analysis_job = repo::analysis::get_job(&pool, analysis_job.id).await.unwrap();
    let identification_job = repo::identification::get_job(&pool, identification_job.id).await.unwrap();
    assert_eq!((analysis_job.processed, analysis_job.total), (0, 1));
    assert_eq!((identification_job.processed, identification_job.total), (0, 1));

    repo::library::delete_track(&pool, second).await.unwrap();
    let analysis_job = repo::analysis::get_job(&pool, analysis_job.id).await.unwrap();
    let identification_job = repo::identification::get_job(&pool, identification_job.id).await.unwrap();
    assert_eq!((analysis_job.processed, analysis_job.total), (0, 0));
    assert_eq!((identification_job.processed, identification_job.total), (0, 0));
    assert!(repo::analysis::finish_if_drained(&pool, analysis_job.id).await.unwrap());
    assert!(repo::identification::finish_if_drained(&pool, identification_job.id).await.unwrap());
}

/// A forced job-counter write error rolls back the terminal row and returns the
/// exact claim to pending; a newer token cannot be recovered accidentally.
#[tokio::test]
async fn analysis_counter_write_failure_recovers_claim() {
    let pool = pool().await;
    let id = add_queued_track(&pool, "Counter failure").await;
    let job = repo::analysis::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_analysis_counter BEFORE UPDATE ON analysis_jobs \
         BEGIN SELECT RAISE(ABORT, 'forced counter failure'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let result = repo::analysis::save_skipped(
        &pool, id, job.id, claim.claim_token, claim.attempts, 1, "codec",
    )
    .await;
    assert!(result.is_err());
    let (status, _, attempts, _, _) = analysis_row(&pool, id).await;
    assert_eq!((status.as_str(), attempts), ("pending", 1));
    let owner: (Option<i64>,) = sqlx::query_as("SELECT claim_job_id FROM track_analysis WHERE track_id = ?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(owner.0, None);
    let current = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.skipped, current.total), (0, 0, 1));

    sqlx::query("DROP TRIGGER fail_analysis_counter").execute(&pool).await.unwrap();
    let fresh = repo::analysis::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_ne!(fresh.claim_token, claim.claim_token);
    assert!(repo::analysis::save_skipped(&pool, id, job.id, fresh.claim_token, fresh.attempts, 1, "codec")
        .await
        .unwrap());
    let current = repo::analysis::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.skipped, current.total), (1, 1, 1));
}

/// Identification counter failures have the same exact-claim recovery behavior.
#[tokio::test]
async fn identification_counter_write_failure_recovers_claim() {
    let pool = pool().await;
    let id = add_identification_track(&pool, "ID counter failure").await;
    let job = repo::identification::create_job(&pool, "manual", 1).await.unwrap();
    let claim = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_identification_counter BEFORE UPDATE ON identification_jobs \
         BEGIN SELECT RAISE(ABORT, 'forced counter failure'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let result = repo::identification::save_skipped(
        &pool, id, job.id, claim.claim_token, claim.attempts, 1, "codec",
    )
    .await;
    assert!(result.is_err());
    let (status, attempts, _, owner, token, _) = identification_row(&pool, id).await;
    assert_eq!((status.as_str(), attempts, owner), ("pending", 1, None));
    assert_eq!(token, claim.claim_token + 1);
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.skipped, current.total), (0, 0, 1));

    sqlx::query("DROP TRIGGER fail_identification_counter").execute(&pool).await.unwrap();
    let fresh = repo::identification::claim_next(&pool, job.id, 1).await.unwrap().unwrap();
    assert_ne!(fresh.claim_token, claim.claim_token);
    assert!(repo::identification::save_skipped(&pool, id, job.id, fresh.claim_token, fresh.attempts, 1, "codec")
        .await
        .unwrap());
    let current = repo::identification::get_job(&pool, job.id).await.unwrap();
    assert_eq!((current.processed, current.skipped, current.total), (1, 1, 1));
}
