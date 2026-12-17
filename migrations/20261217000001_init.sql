-- Ferrox indexer schema.
--
-- Conventions
-- * Every on-chain u64 is NUMERIC(20,0) and every u128 NUMERIC(39,0), so no
--   value is truncated or reinterpreted as signed. Aggregates that can exceed
--   u64 (volumes, level sizes) are NUMERIC(40,0).
-- * Prices are in ticks and quantities in base lots, exactly as on-chain.
--   The API converts to human units using the market's lot/tick sizes.
-- * Slots are BIGINT (they will not reach 2^63).
-- * Addresses and signatures are base58 TEXT.

CREATE TABLE markets (
    address           TEXT PRIMARY KEY,
    authority         TEXT NOT NULL,
    base_mint         TEXT NOT NULL,
    quote_mint        TEXT NOT NULL,
    bids              TEXT NOT NULL,
    asks              TEXT NOT NULL,
    event_queue       TEXT NOT NULL,
    base_decimals     SMALLINT NOT NULL,
    quote_decimals    SMALLINT NOT NULL,
    base_lot_size     NUMERIC(20, 0) NOT NULL,
    quote_tick_size   NUMERIC(20, 0) NOT NULL,
    taker_fee_bps     INTEGER NOT NULL,
    maker_fee_bps     INTEGER NOT NULL,
    created_slot      BIGINT NOT NULL,
    created_signature TEXT NOT NULL,
    created_at        TIMESTAMPTZ NOT NULL
);

-- Raw log of every indexed event, and the idempotency gate: derived tables
-- are only updated when the (signature, event_index) row is new. `data` is
-- the event exactly as emitted (Anchor discriminator + borsh), so the log
-- can be replayed through `ferrox_client::events`.
CREATE TABLE events (
    signature   TEXT NOT NULL,
    event_index INTEGER NOT NULL,
    slot        BIGINT NOT NULL,
    market      TEXT NOT NULL,
    kind        TEXT NOT NULL,
    data        BYTEA NOT NULL,
    indexed_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (signature, event_index)
);
CREATE INDEX events_market_slot ON events (market, slot);

-- One row per placement. A placement that rested has an order_id; one that
-- only took liquidity (or expired) has none.
CREATE TABLE orders (
    id              BIGSERIAL PRIMARY KEY,
    market          TEXT NOT NULL REFERENCES markets (address),
    signature       TEXT NOT NULL,
    event_index     INTEGER NOT NULL,
    order_id        NUMERIC(39, 0),
    open_orders     TEXT NOT NULL,
    owner           TEXT NOT NULL,
    side            SMALLINT NOT NULL CHECK (side IN (0, 1)),
    order_type      SMALLINT NOT NULL CHECK (order_type BETWEEN 0 AND 3),
    limit_price     NUMERIC(20, 0) NOT NULL,
    client_order_id NUMERIC(20, 0) NOT NULL,
    original_lots   NUMERIC(20, 0) NOT NULL,
    filled_lots     NUMERIC(20, 0) NOT NULL,
    -- Quantity resting on the book now (0 unless status = 'open').
    remaining_lots  NUMERIC(20, 0) NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('open', 'filled', 'cancelled', 'closed')),
    -- cancelled: owner | self_trade | evicted; closed: expired.
    close_reason    TEXT CHECK (close_reason IN ('owner', 'self_trade', 'evicted', 'expired')),
    placed_slot     BIGINT NOT NULL,
    placed_at       TIMESTAMPTZ NOT NULL,
    updated_slot    BIGINT NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL,
    UNIQUE (signature, event_index),
    CHECK ((status = 'open') = (remaining_lots > 0)),
    CHECK (filled_lots + remaining_lots <= original_lots)
);
-- Order ids are unique per market forever (they embed a sequence number).
CREATE UNIQUE INDEX orders_market_order_id ON orders (market, order_id) WHERE order_id IS NOT NULL;
CREATE INDEX orders_open_book ON orders (market, side, limit_price) WHERE status = 'open';
CREATE INDEX orders_owner ON orders (owner, id DESC);

CREATE TABLE fills (
    id                    BIGSERIAL PRIMARY KEY,
    market                TEXT NOT NULL REFERENCES markets (address),
    -- Event-queue sequence number: unique per market.
    seq_num               NUMERIC(20, 0) NOT NULL,
    signature             TEXT NOT NULL,
    event_index           INTEGER NOT NULL,
    fill_index            INTEGER NOT NULL,
    slot                  BIGINT NOT NULL,
    ts                    TIMESTAMPTZ NOT NULL,
    taker_side            SMALLINT NOT NULL CHECK (taker_side IN (0, 1)),
    taker_open_orders     TEXT NOT NULL,
    taker_owner           TEXT NOT NULL,
    taker_client_order_id NUMERIC(20, 0) NOT NULL,
    maker_open_orders     TEXT NOT NULL,
    -- NULL only if the maker's placement predates the indexed history.
    maker_owner           TEXT,
    maker_order_id        NUMERIC(39, 0) NOT NULL,
    maker_client_order_id NUMERIC(20, 0) NOT NULL,
    price                 NUMERIC(20, 0) NOT NULL,
    quantity              NUMERIC(20, 0) NOT NULL,
    quote_notional        NUMERIC(40, 0) NOT NULL,
    maker_out             BOOLEAN NOT NULL,
    UNIQUE (market, seq_num)
);
CREATE INDEX fills_market_id ON fills (market, id DESC);
CREATE INDEX fills_taker_owner ON fills (taker_owner, id DESC);
CREATE INDEX fills_maker_owner ON fills (maker_owner, id DESC);

CREATE TABLE candles (
    market         TEXT NOT NULL REFERENCES markets (address),
    resolution     TEXT NOT NULL CHECK (resolution IN ('1m', '5m', '1h')),
    bucket         TIMESTAMPTZ NOT NULL,
    open           NUMERIC(20, 0) NOT NULL,
    high           NUMERIC(20, 0) NOT NULL,
    low            NUMERIC(20, 0) NOT NULL,
    close          NUMERIC(20, 0) NOT NULL,
    base_lots      NUMERIC(40, 0) NOT NULL,
    quote_notional NUMERIC(40, 0) NOT NULL,
    trades         BIGINT NOT NULL,
    PRIMARY KEY (market, resolution, bucket)
);

-- Price-level changes, for WebSocket book deltas. `quantity` is the new
-- total resting at (side, price); 0 means the level is gone. The id gives
-- clients a gap-free sequence per market. Pruned after a retention window.
CREATE TABLE book_updates (
    id         BIGSERIAL PRIMARY KEY,
    market     TEXT NOT NULL REFERENCES markets (address),
    slot       BIGINT NOT NULL,
    signature  TEXT NOT NULL,
    side       SMALLINT NOT NULL CHECK (side IN (0, 1)),
    price      NUMERIC(20, 0) NOT NULL,
    quantity   NUMERIC(40, 0) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX book_updates_market_id ON book_updates (market, id);
CREATE INDEX book_updates_created_at ON book_updates (created_at);

-- Where ingestion resumes after a restart.
CREATE TABLE indexer_cursor (
    program_id     TEXT PRIMARY KEY,
    last_signature TEXT NOT NULL,
    last_slot      BIGINT NOT NULL,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
