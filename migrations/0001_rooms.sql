-- A couple's room. The room key never reaches this database: it lives only in the invite
-- link's URL fragment and in the request that uses it.
CREATE TABLE rooms (
    id uuid PRIMARY KEY,
    status text NOT NULL DEFAULT 'CREATED'
        CHECK (status IN ('CREATED', 'WAITING_FOR_PARTNER', 'OPENED', 'EXPIRED')),
    -- The verification level both partners must complete, chosen at creation (brief decision 6).
    base_level text NOT NULL,
    modules text[] NOT NULL DEFAULT '{}',
    -- An AES-GCM nonce and tag over an empty message under the room key. It lets every submit
    -- check the key without the server holding it.
    key_check bytea NOT NULL CHECK (octet_length(key_check) = 28),
    shared_report jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((status = 'OPENED') = (shared_report IS NOT NULL))
);

CREATE INDEX rooms_waiting ON rooms (created_at) WHERE status IN ('CREATED', 'WAITING_FOR_PARTNER');

-- One row per partner. Only the SHA-256 of a participant token is stored.
CREATE TABLE participants (
    room_id uuid NOT NULL REFERENCES rooms (id) ON DELETE CASCADE,
    partner text NOT NULL CHECK (partner IN ('a', 'b')),
    token_hash bytea NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    private_result jsonb,
    PRIMARY KEY (room_id, partner)
);

-- The first partner's input, encrypted with the room key. At most one per room, and deleted when
-- the room opens or expires.
CREATE TABLE sealed_inputs (
    room_id uuid PRIMARY KEY REFERENCES rooms (id) ON DELETE CASCADE,
    partner text NOT NULL CHECK (partner IN ('a', 'b')),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) >= 16),
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Each status change with its time. It holds no amounts and no input.
CREATE TABLE room_events (
    id bigserial PRIMARY KEY,
    room_id uuid NOT NULL REFERENCES rooms (id) ON DELETE CASCADE,
    event text NOT NULL
        CHECK (event IN ('ROOM_CREATED', 'FIRST_SUBMITTED', 'SECOND_SUBMITTED', 'TTL_EXPIRED')),
    from_status text,
    to_status text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX room_events_room ON room_events (room_id);
CREATE UNIQUE INDEX room_events_once ON room_events (room_id, event)
    WHERE event IN ('ROOM_CREATED', 'SECOND_SUBMITTED', 'TTL_EXPIRED');
