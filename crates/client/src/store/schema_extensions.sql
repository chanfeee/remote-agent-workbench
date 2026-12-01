CREATE TABLE IF NOT EXISTS extension_routes (
    server_id TEXT REFERENCES connections(id) ON DELETE CASCADE,
    workspace_path TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    route TEXT NOT NULL,
    CHECK (server_id IS NOT NULL OR workspace_path = ''),
    CHECK (
        (kind = 'mcp' AND route IN ('local', 'remote', 'off')) OR
        (kind = 'skill' AND route IN ('remote', 'local_sync', 'off'))
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS extension_route_scope
    ON extension_routes(COALESCE(server_id, ''), workspace_path, kind, name);

CREATE TABLE IF NOT EXISTS shell_change_overlays (
    server TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
    thread TEXT NOT NULL,
    item TEXT NOT NULL,
    changes TEXT NOT NULL,
    turn TEXT,
    ambiguous INTEGER NOT NULL DEFAULT 0 CHECK (ambiguous IN (0, 1)),
    PRIMARY KEY(server, thread, item)
);

CREATE TRIGGER IF NOT EXISTS shell_change_overlays_session_delete
AFTER DELETE ON local_sessions
BEGIN
    DELETE FROM shell_change_overlays
    WHERE server=OLD.server AND thread=OLD.id;
END;
