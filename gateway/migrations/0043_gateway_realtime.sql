-- Ephemeral routing state. No bearer secrets or event bodies in NOTIFY.
CREATE UNLOGGED TABLE ws_tickets (
    digest text PRIMARY KEY,
    session_id uuid NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX ws_ticket_expiry ON ws_tickets(expires_at);

CREATE UNLOGGED TABLE gateway_watches (
    gateway uuid NOT NULL,
    handle bigint NOT NULL,
    topic uuid NOT NULL,
    workspace boolean NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (gateway,handle)
);
CREATE INDEX gateway_watch_topic ON gateway_watches(topic,workspace,expires_at);

CREATE UNLOGGED TABLE gateway_frames (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    gateway uuid NOT NULL,
    handle bigint NOT NULL,
    topic uuid NOT NULL,
    workspace boolean NOT NULL,
    frame jsonb NOT NULL,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '30 seconds'
);
CREATE INDEX gateway_frames_inbox ON gateway_frames(gateway,seq);
CREATE INDEX gateway_frames_expiry ON gateway_frames(expires_at);

CREATE UNLOGGED TABLE gateway_approvals (
    request_id uuid PRIMARY KEY,
    gateway uuid NOT NULL,
    thread_id uuid NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE UNLOGGED TABLE gateway_commands (
    id uuid PRIMARY KEY,
    gateway uuid NOT NULL,
    command jsonb NOT NULL,
    claimed boolean NOT NULL DEFAULT false,
    success boolean,
    expires_at timestamptz NOT NULL DEFAULT now()+interval '10 seconds'
);
CREATE INDEX gateway_command_inbox ON gateway_commands(gateway) WHERE NOT claimed;
