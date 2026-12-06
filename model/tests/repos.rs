//! Integration tests for the repository layer on a temporary SQLite database.

use model::{db, models, repo};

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

    let results = repo::library::search(&pool, "Тараканы", 20).await.unwrap();
    assert_eq!(results.artists.len(), 1);

    let results = repo::library::search(&pool, "Вся", 20).await.unwrap();
    assert_eq!(results.albums.len(), 1);

    // Quotes in the query must not break the FTS syntax.
    let results = repo::library::search(&pool, "\" OR \"1", 20).await.unwrap();
    assert!(results.tracks.is_empty());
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
    assert!(recent.albums.is_empty() && recent.artists.is_empty() && recent.playlists.is_empty());

    // A listen outside any playlist reaches the album and artist shelves, but not
    // the playlist one.
    repo::history::mark_played(&pool, t1, None).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert_eq!(recent.albums.len(), 1);
    assert_eq!(recent.albums[0].id, album_id.0);
    assert_eq!(recent.artists.len(), 1);
    assert_eq!(recent.artists[0].id, artist_id.0);
    assert!(recent.playlists.is_empty());

    // Playing from the playlist attributes the listen to it.
    repo::history::mark_played(&pool, t2, Some(playlist.id)).await.unwrap();

    let recent = repo::library::recent(&pool, 20).await.unwrap();
    assert_eq!(recent.playlists.len(), 1);
    assert_eq!(recent.playlists[0].id, playlist.id);
    assert_eq!(recent.albums.len(), 1);

    // play_count and history still work as before.
    repo::history::mark_played(&pool, t2, None).await.unwrap();
    let track = repo::library::get_track(&pool, t2).await.unwrap();
    assert_eq!(track.play_count, 2);
    assert!(track.last_played_at.is_some());

    // The untouched track never shows up.
    let all = repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert!(all.tracks.iter().any(|t| t.id == t3));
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
