-- Verified rooms, Clean Pass holds, signed report tokens, sealed private notices, and retention.
-- Keeps all existing Phase 0 self-typed rows valid.

ALTER TABLE rooms
    DROP CONSTRAINT rooms_status_check,
    DROP CONSTRAINT rooms_check,
    ADD COLUMN checks text[] NOT NULL DEFAULT '{}',
    ADD COLUMN hold_state text,
    ADD COLUMN report_token text,
    ADD COLUMN opened_at timestamptz;

UPDATE rooms r
SET opened_at = coalesce(
    (SELECT max(e.created_at)
     FROM room_events e
     WHERE e.room_id = r.id AND e.to_status = 'OPENED'),
    r.updated_at
)
WHERE r.status = 'OPENED' AND r.opened_at IS NULL;

ALTER TABLE rooms
    ADD CONSTRAINT rooms_status_check
        CHECK (status IN ('CREATED', 'WAITING_FOR_PARTNER', 'HELD', 'OPENED', 'EXPIRED')),
    ADD CONSTRAINT rooms_base_level_check
        CHECK (base_level IN ('SELF_TYPED', 'VERIFIED')),
    ADD CONSTRAINT rooms_checks_valid_check
        CHECK (checks <@ ARRAY['national_tax', 'local_tax', 'health_insurance']::text[]),
    ADD CONSTRAINT rooms_checks_level_check
        CHECK (base_level = 'VERIFIED' OR cardinality(checks) = 0),
    ADD CONSTRAINT rooms_hold_state_values_check
        CHECK (hold_state IN ('FLAGGED_A', 'FLAGGED_B', 'FLAGGED_BOTH', 'DISCLOSED_A', 'DISCLOSED_B')),
    ADD CONSTRAINT rooms_hold_state_status_check
        CHECK ((status = 'HELD') = (hold_state IS NOT NULL)),
    ADD CONSTRAINT rooms_hold_verified_only_check
        CHECK (hold_state IS NULL OR base_level = 'VERIFIED'),
    ADD CONSTRAINT rooms_report_storage_check
        CHECK (
            (shared_report IS NULL OR (status = 'OPENED' AND base_level = 'SELF_TYPED'))
            AND (report_token IS NULL OR (status = 'OPENED' AND base_level = 'VERIFIED'))
            AND NOT (shared_report IS NOT NULL AND report_token IS NOT NULL)
        ),
    ADD CONSTRAINT rooms_opened_at_check
        CHECK (status = 'OPENED' OR opened_at IS NULL);

DROP INDEX rooms_waiting;
CREATE INDEX rooms_waiting ON rooms (created_at)
    WHERE status IN ('CREATED', 'WAITING_FOR_PARTNER', 'HELD');

CREATE INDEX rooms_retention_due ON rooms (coalesce(opened_at, updated_at))
    WHERE status = 'OPENED' AND (shared_report IS NOT NULL OR report_token IS NOT NULL);

ALTER TABLE participants
    ADD COLUMN sealed_private bytea
        CHECK (sealed_private IS NULL OR octet_length(sealed_private) >= 28),
    ADD CONSTRAINT participants_private_exclusive_check
        CHECK (private_result IS NULL OR sealed_private IS NULL);

ALTER TABLE sealed_inputs
    DROP CONSTRAINT sealed_inputs_pkey,
    ADD PRIMARY KEY (room_id, partner);

ALTER TABLE room_events
    DROP CONSTRAINT room_events_event_check,
    ADD CONSTRAINT room_events_event_check CHECK (event IN (
        'ROOM_CREATED',
        'FIRST_SUBMITTED',
        'SECOND_SUBMITTED',
        'HOLD_REQUIRED',
        'DISCLOSED',
        'REVERIFIED',
        'REPORT_REFRESHED',
        'TTL_EXPIRED'
    ));

CREATE INDEX room_events_refresh ON room_events (room_id, created_at)
    WHERE event = 'REPORT_REFRESHED';
