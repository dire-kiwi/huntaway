-- The schema of a board.db as text, to compare one the TypeScript server migrated with one this crate migrated
-- (rust/store/scripts/dump-ts-schema.sh runs it with the sqlite3 shell; tests/schema.rs runs it with rusqlite).
-- Every statement returns rows of one text column; the output is each row followed by a newline.
SELECT '-- pragma ' || name || ' = ' || value FROM (
  SELECT 'journal_mode' AS name, journal_mode AS value FROM pragma_journal_mode
  UNION ALL SELECT 'page_size', page_size FROM pragma_page_size
  UNION ALL SELECT 'auto_vacuum', auto_vacuum FROM pragma_auto_vacuum
  UNION ALL SELECT 'encoding', encoding FROM pragma_encoding
  UNION ALL SELECT 'user_version', user_version FROM pragma_user_version
  UNION ALL SELECT 'application_id', application_id FROM pragma_application_id
);
SELECT '-- migration ' || name FROM migrations ORDER BY name;
SELECT '-- ' || type || ' ' || name || ' on ' || tbl_name || char(10) || coalesce(sql || ';', '-- (made by SQLite)') || char(10)
  FROM sqlite_master ORDER BY type, name;
