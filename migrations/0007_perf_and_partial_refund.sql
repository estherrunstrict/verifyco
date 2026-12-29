ALTER TABLE payments
    ADD COLUMN refunded_amount_won bigint
        CHECK (
            refunded_amount_won IS NULL
            OR (refunded_amount_won > 0 AND refunded_amount_won <= amount_won)
        );

UPDATE payments
SET refunded_amount_won = amount_won
WHERE status = 'REFUNDED'
  AND refunded_amount_won IS NULL;

CREATE INDEX payments_room_created
    ON payments (room_id, created_at ASC, id ASC);

CREATE INDEX payment_webhooks_received_at
    ON payment_webhooks (received_at);
