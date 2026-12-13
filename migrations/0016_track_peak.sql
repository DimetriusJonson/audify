-- Measured sample peak of the decoded fragment, in dBFS (20*log10 of the max
-- absolute sample). The player caps the normalization boost so the peak stays
-- at or below -1 dBFS (doc/volume-normalization-plan.md §6, phase 2).
ALTER TABLE track_analysis ADD COLUMN sample_peak_dbfs REAL;
