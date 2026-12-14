export const SCHEMA = `
CREATE TABLE IF NOT EXISTS events (
  ts DateTime64(3, 'UTC') CODEC(Delta, ZSTD(1)),
  inserted_at DateTime DEFAULT now(),
  host_id LowCardinality(String),
  host_name LowCardinality(String),
  version LowCardinality(String),
  profile LowCardinality(String),
  project_id LowCardinality(String),
  project_key LowCardinality(String),
  task_id String,
  task_key String,
  task_title String,
  run_id String,
  session_id String,
  event LowCardinality(String),
  kind LowCardinality(String),
  runtime LowCardinality(String),
  model LowCardinality(String),
  effort LowCardinality(String),
  tool LowCardinality(String),
  status LowCardinality(String),
  outcome LowCardinality(String),
  duration_ms UInt64 DEFAULT 0,
  wait_ms UInt64 DEFAULT 0,
  num_turns UInt32 DEFAULT 0,
  input_tokens UInt64 DEFAULT 0,
  output_tokens UInt64 DEFAULT 0,
  cache_read_tokens UInt64 DEFAULT 0,
  cache_write_tokens UInt64 DEFAULT 0,
  reasoning_tokens UInt64 DEFAULT 0,
  cost_usd Float64 DEFAULT 0,
  estimated Bool DEFAULT false,
  exit_code Int32 DEFAULT 0,
  error String CODEC(ZSTD(3)),
  attrs Map(LowCardinality(String), String),
  INDEX run_bf run_id TYPE bloom_filter GRANULARITY 4
) ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (project_id, task_id, ts)
TTL toDateTime(ts) + INTERVAL 2 YEAR
SETTINGS non_replicated_deduplication_window = 1000, ttl_only_drop_parts = 1;

CREATE TABLE IF NOT EXISTS agent_events (
  ts DateTime64(3, 'UTC') CODEC(Delta, ZSTD(1)),
  inserted_at DateTime DEFAULT now(),
  host_id LowCardinality(String),
  host_name LowCardinality(String),
  version LowCardinality(String),
  profile LowCardinality(String),
  project_id LowCardinality(String),
  project_key LowCardinality(String),
  task_id String,
  task_key String,
  task_title String,
  run_id String,
  runtime LowCardinality(String),
  agent_version LowCardinality(String),
  event LowCardinality(String),
  session_id String,
  prompt_id String,
  model LowCardinality(String),
  tool LowCardinality(String),
  decision LowCardinality(String),
  decision_source LowCardinality(String),
  success Int8 DEFAULT -1,
  duration_ms UInt64 DEFAULT 0,
  status_code UInt16 DEFAULT 0,
  input_tokens UInt64 DEFAULT 0,
  output_tokens UInt64 DEFAULT 0,
  cache_read_tokens UInt64 DEFAULT 0,
  cache_write_tokens UInt64 DEFAULT 0,
  reasoning_tokens UInt64 DEFAULT 0,
  cost_usd Float64 DEFAULT 0,
  error String CODEC(ZSTD(3)),
  attrs Map(LowCardinality(String), String),
  INDEX run_bf run_id TYPE bloom_filter GRANULARITY 4
) ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (project_id, task_id, ts)
TTL toDateTime(ts) + INTERVAL 1 YEAR
SETTINGS non_replicated_deduplication_window = 1000, ttl_only_drop_parts = 1;

CREATE TABLE IF NOT EXISTS logs (
  ts DateTime64(3, 'UTC') CODEC(Delta, ZSTD(1)),
  inserted_at DateTime DEFAULT now(),
  host_id LowCardinality(String),
  host_name LowCardinality(String),
  version LowCardinality(String),
  level LowCardinality(String),
  module LowCardinality(String),
  message String CODEC(ZSTD(3)),
  task_id String,
  run_id String,
  attrs Map(LowCardinality(String), String)
) ENGINE = MergeTree
PARTITION BY toYYYYMMDD(ts)
ORDER BY (host_id, level, ts)
TTL toDateTime(ts) + INTERVAL 30 DAY
SETTINGS non_replicated_deduplication_window = 1000, ttl_only_drop_parts = 1;

CREATE TABLE IF NOT EXISTS metrics (
  ts DateTime64(3, 'UTC') CODEC(Delta, ZSTD(1)),
  host_id LowCardinality(String),
  host_name LowCardinality(String),
  version LowCardinality(String),
  name LowCardinality(String),
  value Float64,
  labels Map(LowCardinality(String), String)
) ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (name, host_id, ts)
TTL toDateTime(ts) + INTERVAL 90 DAY
SETTINGS non_replicated_deduplication_window = 1000, ttl_only_drop_parts = 1;
`

export const TABLES = ["events", "agent_events", "logs", "metrics"] as const
export type Table = (typeof TABLES)[number]
export const isTable = (name: string): name is Table => (TABLES as ReadonlyArray<string>).includes(name)
