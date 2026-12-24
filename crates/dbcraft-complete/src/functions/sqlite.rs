pub(super) const TYPES: &str = "INTEGER, TEXT, REAL, BLOB, NUMERIC";

pub(super) const FUNCTIONS: &str = "\
count|expresión|entero
sum|número|número
avg|número|real
min|valor, ...|valor
max|valor, ...|valor
total|número|real
coalesce|valor, ...|valor
ifnull|valor, valor|valor
nullif|valor, valor|valor
iif|condición, sí, no|valor
date|fecha, modificador, ...|texto
time|fecha, modificador, ...|texto
datetime|fecha, modificador, ...|texto
julianday|fecha, modificador, ...|real
unixepoch|fecha, modificador, ...|entero
strftime|formato, fecha, modificador, ...|texto
timediff|fecha, fecha|texto
current_date|-|texto
current_time|-|texto
current_timestamp|-|texto
lower|texto|texto
upper|texto|texto
length|texto|entero
octet_length|valor|entero
trim|texto, caracteres|texto
ltrim|texto, caracteres|texto
rtrim|texto, caracteres|texto
substr|texto, inicio, largo|texto
instr|texto, parte|entero
replace|texto, de, a|texto
concat|valor, ...|texto
concat_ws|separador, valor, ...|texto
printf|formato, valor, ...|texto
format|formato, valor, ...|texto
hex|valor|texto
unhex|texto|blob
quote|valor|texto
char|código, ...|texto
unicode|texto|entero
group_concat|valor, separador|texto
string_agg|valor, separador|texto
abs|número|número
round|número, decimales|real
sign|número|entero
random||entero
randomblob|bytes|blob
zeroblob|bytes|blob
row_number||entero
rank||entero
dense_rank||entero
percent_rank||real
cume_dist||real
ntile|grupos|entero
lag|valor, filas, omisión|valor
lead|valor, filas, omisión|valor
first_value|valor|valor
last_value|valor|valor
nth_value|valor, n|valor
json|texto|json
jsonb|texto|blob
json_array|valor, ...|json
json_object|clave, valor, ...|json
json_extract|json, ruta, ...|valor
json_set|json, ruta, valor|json
json_insert|json, ruta, valor|json
json_replace|json, ruta, valor|json
json_remove|json, ruta, ...|json
json_patch|json, json|json
json_array_length|json, ruta|entero
json_type|json, ruta|texto
json_valid|texto|entero
json_quote|valor|json
json_pretty|json|texto
json_group_array|valor|json
json_group_object|clave, valor|json
*json_each|json, ruta|filas
*json_tree|json, ruta|filas
*pragma_table_info|tabla|filas
*pragma_table_xinfo|tabla|filas
*pragma_index_list|tabla|filas
*pragma_foreign_key_list|tabla|filas
typeof|valor|texto
last_insert_rowid||entero
changes||entero
total_changes||entero
likelihood|condición, probabilidad|valor
sqlite_version||texto";
