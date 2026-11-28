-- The media proxy's signing key (crates/server/src/media_proxy.rs): made on
-- first start, so remote pictures and videos are only fetched for addresses
-- this server handed out. Keeping it here means no new setting is needed and
-- signed addresses survive restarts.
CREATE TABLE media_proxy_key (
    id SMALLINT PRIMARY KEY CHECK (id = 1),
    key BYTEA NOT NULL CHECK (octet_length(key) = 32),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
