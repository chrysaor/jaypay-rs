SET LOCAL lock_timeout = '5s';

ALTER TABLE public.payout_block VALIDATE CONSTRAINT payout_block_cause_check;
