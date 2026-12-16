ALTER TABLE room_events
    DROP CONSTRAINT room_events_event_check,
    ADD COLUMN partner text CHECK (partner IN ('a', 'b')),
    ADD COLUMN reason text
        CHECK (reason IN ('cancelled', 'timeout', 'provider_error', 'session_expired')),
    ADD CONSTRAINT room_events_event_check CHECK (event IN (
        'ROOM_CREATED',
        'PAYMENT_CONFIRMED',
        'AUTH_STARTED',
        'AUTH_FAILED',
        'FIRST_SUBMITTED',
        'SECOND_SUBMITTED',
        'HOLD_REQUIRED',
        'DISCLOSED',
        'REVERIFIED',
        'REPORT_REFRESHED',
        'TTL_EXPIRED',
        'REFUNDED'
    )),
    ADD CONSTRAINT room_events_auth_fields_check CHECK (
        (event = 'AUTH_STARTED' AND partner IS NOT NULL AND reason IS NULL)
        OR (event = 'AUTH_FAILED' AND partner IS NOT NULL AND reason IS NOT NULL)
        OR (event NOT IN ('AUTH_STARTED', 'AUTH_FAILED') AND partner IS NULL AND reason IS NULL)
    );

CREATE INDEX room_events_auth ON room_events (room_id, event, partner)
    WHERE event IN ('AUTH_STARTED', 'AUTH_FAILED');
