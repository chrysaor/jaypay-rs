CREATE INDEX payment_of_merchant ON payment (franchise_id, payment_id);

CREATE INDEX payout_of_merchant ON payout (merchant_id, payout_id);
