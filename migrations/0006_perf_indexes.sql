DROP INDEX IF EXISTS room_events_created;

CREATE INDEX rooms_created_at_id ON rooms (created_at, id);

CREATE INDEX room_events_funnel ON room_events (event, room_id)
    INCLUDE (created_at, same_client)
    WHERE event IN ('SECOND_SUBMITTED', 'TTL_EXPIRED');

CREATE INDEX payments_refund_failed ON payments (updated_at DESC, id DESC)
    WHERE status = 'REFUND_FAILED';
