-- Полный замер громкости по ITU-R BS.1770 / EBU R128 для нормализации
-- «как в Spotify» (doc/spotify-normalization-plan.md §3.3).
--
-- integrated_lufs — интегрированная громкость (LUFS-I) всего трека, measured
--   по исходным каналам и частоте без downmix/ресемплинга/обрезки тишины.
-- true_peak_dbtp — максимальный истинный пик (dBTP) по всем каналам,
--   Mode::TRUE_PEAK (4x oversampling) ebur128. NULL — тишина или формат не
--   поддерживается анализатором.
--
-- Старые loudness_lufs (120-секундное моно-окно) и sample_peak_dbfs (моно-пик)
-- остаются: они питают умные подборки и не должны подмешиваться в новую
-- формулу нормализации.
ALTER TABLE track_analysis ADD COLUMN integrated_lufs REAL;
ALTER TABLE track_analysis ADD COLUMN true_peak_dbtp REAL;
