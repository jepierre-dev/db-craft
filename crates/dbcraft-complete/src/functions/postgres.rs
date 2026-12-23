pub(super) const TYPES: &str = "integer, bigint, text, boolean, numeric, timestamptz, timestamp, \
date, uuid, jsonb, varchar, smallint, real, double precision, time, timetz, interval, json, bytea, \
char, inet, cidr, macaddr, tsvector, tsquery, xml, money, bit, oid, regclass, int4range, \
int8range, numrange, daterange, tsrange, tstzrange";

pub(super) const FUNCTIONS: &str = "\
count|expresión|bigint
sum|número|número
avg|número|numeric
min|valor|valor
max|valor|valor
coalesce|valor, ...|valor
nullif|valor, valor|valor
greatest|valor, ...|valor
least|valor, ...|valor
now||timestamptz
current_date|-|date
current_timestamp|-|timestamptz
current_time|-|timetz
localtimestamp|-|timestamp
current_user|-|name
session_user|-|name
clock_timestamp||timestamptz
statement_timestamp||timestamptz
age|fecha, fecha|interval
date_trunc|unidad, fecha|timestamp
date_part|unidad, fecha|double precision
date_bin|intervalo, fecha, origen|timestamp
extract|unidad FROM fecha|numeric
to_char|valor, formato|text
to_date|texto, formato|date
to_number|texto, formato|numeric
to_timestamp|texto, formato|timestamptz
make_date|año, mes, día|date
make_interval|años, meses, ...|interval
lower|texto|text
upper|texto|text
initcap|texto|text
length|texto|integer
char_length|texto|integer
octet_length|texto|integer
trim|texto|text
btrim|texto, caracteres|text
ltrim|texto, caracteres|text
rtrim|texto, caracteres|text
lpad|texto, largo, relleno|text
rpad|texto, largo, relleno|text
left|texto, n|text
right|texto, n|text
substring|texto, inicio, largo|text
position|parte IN texto|integer
strpos|texto, parte|integer
starts_with|texto, prefijo|boolean
replace|texto, de, a|text
translate|texto, de, a|text
repeat|texto, n|text
reverse|texto|text
split_part|texto, separador, n|text
concat|valor, ...|text
concat_ws|separador, valor, ...|text
format|formato, valor, ...|text
quote_ident|texto|text
quote_literal|texto|text
md5|texto|text
sha256|bytes|bytea
encode|bytes, formato|text
decode|texto, formato|bytea
regexp_replace|texto, patrón, nuevo|text
regexp_match|texto, patrón|text[]
regexp_like|texto, patrón|boolean
regexp_count|texto, patrón|integer
*regexp_matches|texto, patrón|text[]
*regexp_split_to_table|texto, patrón|text
string_to_array|texto, separador|text[]
*string_to_table|texto, separador|text
string_agg|texto, separador|text
array_agg|valor|array
array_length|array, dimensión|integer
array_position|array, valor|integer
array_append|array, valor|array
array_remove|array, valor|array
array_cat|array, array|array
array_to_string|array, separador|text
cardinality|array|integer
*unnest|array|filas
*generate_series|desde, hasta, paso|filas
*generate_subscripts|array, dimensión|integer
bool_and|condición|boolean
bool_or|condición|boolean
every|condición|boolean
abs|número|número
ceil|número|número
floor|número|número
round|número, decimales|numeric
trunc|número, decimales|numeric
mod|número, número|número
power|base, exponente|número
sqrt|número|número
cbrt|número|double precision
exp|número|número
ln|número|número
log|número|número
sign|número|número
pi||double precision
random||double precision
gen_random_uuid||uuid
stddev|número|número
variance|número|número
corr|número, número|double precision
percentile_cont|fracción|double precision
percentile_disc|fracción|valor
mode||valor
row_number||bigint
rank||bigint
dense_rank||bigint
percent_rank||double precision
cume_dist||double precision
ntile|grupos|integer
lag|valor, filas, omisión|valor
lead|valor, filas, omisión|valor
first_value|valor|valor
last_value|valor|valor
nth_value|valor, n|valor
to_json|valor|json
to_jsonb|valor|jsonb
json_agg|valor|json
jsonb_agg|valor|jsonb
json_object_agg|clave, valor|json
jsonb_object_agg|clave, valor|jsonb
json_build_object|clave, valor, ...|json
jsonb_build_object|clave, valor, ...|jsonb
json_build_array|valor, ...|json
jsonb_build_array|valor, ...|jsonb
jsonb_set|json, ruta, valor|jsonb
jsonb_insert|json, ruta, valor|jsonb
jsonb_strip_nulls|json|jsonb
jsonb_typeof|json|text
jsonb_array_length|json|integer
jsonb_extract_path_text|json, clave, ...|text
jsonb_path_exists|json, ruta|boolean
jsonb_pretty|json|text
*jsonb_array_elements|json|jsonb
*jsonb_array_elements_text|json|text
*jsonb_each|json|filas
*jsonb_each_text|json|filas
*jsonb_object_keys|json|text
*json_array_elements|json|json
*json_each|json|filas
row_to_json|fila|json
to_tsvector|texto|tsvector
to_tsquery|texto|tsquery
plainto_tsquery|texto|tsquery
websearch_to_tsquery|texto|tsquery
ts_rank|vector, consulta|real
nextval|secuencia|bigint
currval|secuencia|bigint
setval|secuencia, valor|bigint
lastval||bigint
current_setting|ajuste|text
set_config|ajuste, valor, local|text
current_database||name
current_schema||name
version||text
pg_typeof|valor|regtype
pg_size_pretty|bytes|text
pg_total_relation_size|tabla|bigint
pg_relation_size|tabla|bigint
pg_database_size|base|bigint
pg_backend_pid||integer
pg_cancel_backend|pid|boolean
pg_terminate_backend|pid|boolean
pg_sleep|segundos|void
pg_get_viewdef|vista|text
pg_get_functiondef|función|text
pg_get_indexdef|índice|text
grouping|expresión, ...|integer
width_bucket|valor, mínimo, máximo, partes|integer";
