CREATE TABLE extension_routes (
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

CREATE UNIQUE INDEX extension_route_scope
    ON extension_routes(COALESCE(server_id, ''), workspace_path, kind, name);
