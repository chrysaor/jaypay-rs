SET LOCAL lock_timeout = '5s';

ALTER TABLE payment ADD COLUMN close_acknowledged_at timestamptz;
