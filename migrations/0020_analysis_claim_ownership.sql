-- A track row can have only one live claim. The job id identifies its owner;
-- the per-row token changes on every claim, even when attempts are reset.
ALTER TABLE track_analysis
    ADD COLUMN claim_job_id INTEGER REFERENCES analysis_jobs(id) ON DELETE SET NULL;
ALTER TABLE track_analysis
    ADD COLUMN claim_token INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_track_analysis_claim_job
    ON track_analysis (claim_job_id)
    WHERE claim_job_id IS NOT NULL;
