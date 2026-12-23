# Draft: good first issues

> Not published. Each section is meant to become one GitHub issue with the labels `good first issue` and `bug`. Checked on 2026-12-23 at commit `005731c`, running the code against PostgreSQL 19 and SQLite in memory. Other work is in progress on these areas: check each one again before publishing it.

All of them can be solved in one or two files and tested without opening the interface. For PostgreSQL ones, [CONTRIBUTING.md](../../CONTRIBUTING.md#live-postgresql-tests) explains how to start a test server.

---

## 1. `fix(core): export binary values in full`

**What happens.** CSV and JSON exports cut any binary value longer than 16 bytes. The data is lost without a warning:

```sql
SELECT zeroblob(20) AS a;   -- SQLite
```

exports `0x0000000000000000… (20 bytes)`.

**Why.** `write_csv` and `db_value_to_json` in `crates/dbcraft-core/src/services/exporter.rs` use `DbValue::display_compact()`, which is meant for the grid. The same applies to binary values inside arrays.

**Proposal.** Give the exporter its own text form for `DbValue::Bytes`: `0x` followed by every byte. Leave `display_compact()` as it is, because the grid needs the short form.

**Done when** a test exports a value of more than 16 bytes to CSV and to JSON, and every byte is there. The SQL `INSERT` export already writes it in full.

---

## 2. `fix(core): keep columns with the same name in the JSON export`

**What happens.** `SELECT 1 AS a, 2 AS a` exports `[{"a": 2}]`: the first column disappears. It is common in a `JOIN` where both tables have an `id`. CSV is not affected.

**Why.** `row_to_json_value` in `crates/dbcraft-core/src/services/exporter.rs` inserts each column into a map, so the last one wins.

**Proposal.** Number the repeated names: `a`, `a_2`, `a_3`. Take care that the new name does not match another real column, such as `a, a, a_2`. Compute the names once per result, not once per row. `format_row_json`, used to copy a row, must behave in the same way.

**Done when** tests cover repeated names and the clash with a real column, and results without repetitions stay the same.

---

## 3. `fix(postgres): show JSON exactly as the server sends it`

**What happens.** This query

```sql
SELECT '{"b":1,"a":12345678901234567890.123456789}'::json;
```

shows `{"a":1.2345678901234567e+19,"b":1}`. The number loses digits and the keys change order. The project promises not to lose numeric precision.

**Why.** `map_pg_cell` in `crates/dbcraft-postgres/src/type_mapper.rs` parses the value into `serde_json::Value` and writes it again.

**Proposal.** Read the text without parsing it, with a small type that implements `FromSql`, like `PgNumeric` in that file. `json` arrives as plain UTF-8 text. `jsonb` has one extra byte at the start, the format version, which is `1`.

**Done when** unit tests for the new type cover `json`, `jsonb` and an unknown version, and a test in `tests/live.rs` runs the query above.

---

## 4. `fix(postgres): do not show infinite dates as NULL`

**What happens.** `SELECT 'infinity'::timestamp` and `SELECT 'infinity'::date` show `NULL`. PostgreSQL uses `infinity` to say "no end date", so the user reads the opposite of what is stored.

**Why.** `map_pg_cell` in `crates/dbcraft-postgres/src/type_mapper.rs` uses `.ok().flatten()`: a value that chrono cannot represent is an error, and the error ends up as `NULL`.

**Proposal.** Recognize both special values before decoding. In the binary format, `timestamp` and `timestamptz` are an `i64` and `date` is an `i32`. The maximum means `infinity` and the minimum, `-infinity`. Return `DbValue::DateTime("infinity".into())`.

**Done when** a test in `tests/live.rs` covers both signs for `date`, `timestamp` and `timestamptz`, and a real `NULL` is still `NULL`.

---

## 5. `fix(postgres): decode arrays of booleans, decimals and UUIDs`

**What happens.** Only arrays of text and integers are decoded. `SELECT ARRAY[1.5, 2]::numeric[]` shows `<_numeric (50 bytes)>`, and `SELECT ARRAY[true, false]` shows a string of control characters.

**Why.** Any other type reaches `FallbackValue` in `crates/dbcraft-postgres/src/type_mapper.rs`, which treats the binary data as text when it happens to be valid UTF-8.

**Proposal.** Add `BOOL_ARRAY`, `FLOAT4_ARRAY`, `FLOAT8_ARRAY`, `NUMERIC_ARRAY` and `UUID_ARRAY`. The three existing array branches repeat the same code: a generic helper that receives how to convert each element would replace them. Decimals must stay as `DbValue::Decimal`.

**Out of scope.** `interval`, `inet`, `oid`, `money` and others have the same problem and deserve their own issue.

**Done when** `tests/live.rs` checks each type with a `NULL` among its elements.

---

## 6. `fix(postgres): list indexes on expressions and their real columns`

**What happens.** With these indexes

```sql
CREATE TABLE people (id int PRIMARY KEY, email text);
CREATE INDEX by_lower ON people (lower(email));
CREATE INDEX by_id ON people (id) INCLUDE (email);
```

the structure panel does not list `by_lower`, and shows `by_id` as if `email` were part of the key.

**Why.** The index query of `table_details`, in `crates/dbcraft-postgres/src/introspection.rs`, joins each position of `indkey` with a column. Expressions have position 0, which matches none, and the columns of `INCLUDE` are not told apart.

**Proposal.** Ask PostgreSQL for the text of each key position with `pg_get_indexdef(index, position, true)`, from 1 to `indnkeyatts`.

**Done when** a test in `tests/live.rs` creates the three cases (column, expression and `INCLUDE`) in a temporary table and checks the list. The project supports several PostgreSQL versions: `indnkeyatts` exists since version 11.

---

## 7. `fix(sqlite): group foreign keys of several columns`

**What happens.** A single foreign key `FOREIGN KEY (x, y) REFERENCES a (x, y)` appears as two: `(x) → a(x)` and `(y) → a(y)`.

**Why.** `PRAGMA foreign_key_list` returns one row per column. `handle_table_details`, in `crates/dbcraft-sqlite/src/introspection.rs`, turns each row into a key.

**Proposal.** The first column of the pragma, `id`, says which key a row belongs to, and the second, `seq`, its position. Group by `id` and sort by `seq`. Keep in mind that the referenced column is `NULL` when the statement leaves it out.

**Done when** a test in memory (`:memory:`) covers a table with a key of two columns and another of one.

---

## 8. `fix(sqlite): show generated columns`

**What happens.** With

```sql
CREATE TABLE b (x int, y int, z int GENERATED ALWAYS AS (x + y) VIRTUAL);
```

the explorer and the structure panel show `x` and `y`, but not `z`, although `SELECT *` returns it.

**Why.** `read_table_columns`, in `crates/dbcraft-sqlite/src/introspection.rs`, uses `PRAGMA table_info`, which leaves generated columns out.

**Proposal.** Use `PRAGMA table_xinfo`. It returns the same columns plus `hidden`: `0` is a normal column, `2` and `3` are generated ones, and `1` is a hidden column of a virtual table, which must stay out.

**Done when** a test in memory covers a virtual and a stored generated column.

---

## Spare ideas

Smaller, also checked:

- A PostgreSQL table that was never analyzed shows `~0 filas`, as if it were empty. The server answers `-1`, which means "unknown", and `introspection.rs` turns it into 0 with `GREATEST`.
- `crates/dbcraft-ui/assets/fonts/JetBrainsMono-Medium.ttf` is not used by any code.
- The PostgreSQL driver describes objects in English (`~10 rows`, `matview`) and the explorer shows it in tooltips. Interface texts are in Spanish.
