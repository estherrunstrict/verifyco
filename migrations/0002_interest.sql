-- One row per room whose partners asked for the verified Clean Pass. It holds the room and the
-- time, and nothing about the person who clicked.
CREATE TABLE interest (
    id bigserial PRIMARY KEY,
    room_id uuid NOT NULL UNIQUE REFERENCES rooms (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- The first submitter's client marks: SHA-256 over the room key and the browser cookie, or the
-- room key and the address with the user agent. The room key is never stored, so a mark cannot be
-- tested against a guess. The marks are deleted with the sealed input when the room opens or
-- expires.
ALTER TABLE sealed_inputs
    ADD COLUMN client_cookie_mark bytea CHECK (octet_length(client_cookie_mark) = 32),
    ADD COLUMN client_net_mark bytea CHECK (octet_length(client_net_mark) = 32);

-- Whether both submits came from the same client. Set only on the row that opened the room, and
-- null when either submit carried no mark. It names no person and no client.
ALTER TABLE room_events
    ADD COLUMN same_client boolean CHECK (same_client IS NULL OR event = 'SECOND_SUBMITTED');

CREATE INDEX room_events_created ON room_events (created_at) WHERE event = 'ROOM_CREATED';
