-- Identification claims have the same ownership model as analysis claims.
-- The job id identifies the owner and the token changes on every claim, even
-- when queue reordering/reset restores the same attempt number.
ALTER TABLE track_identification
    ADD COLUMN claim_job_id INTEGER REFERENCES identification_jobs(id) ON DELETE SET NULL;
ALTER TABLE track_identification
    ADD COLUMN claim_token INTEGER NOT NULL DEFAULT 0;

CREATE INDEX idx_track_identification_claim_job
    ON track_identification (claim_job_id)
    WHERE claim_job_id IS NOT NULL;
