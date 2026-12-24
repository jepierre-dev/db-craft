use super::*;

#[test]
fn masks_credentials_in_ddl() {
    for (sql, expected) in [
        (
            "CREATE ROLE app LOGIN PASSWORD 's3cr3t' VALID UNTIL '2030-01-01'",
            "CREATE ROLE app LOGIN PASSWORD '***' VALID UNTIL '2030-01-01'",
        ),
        (
            "alter user app with encrypted password E'a\\'b';",
            "alter user app with encrypted password '***';",
        ),
        (
            "CREATE USER x IDENTIFIED BY 'abc'",
            "CREATE USER x IDENTIFIED BY '***'",
        ),
        (
            "SELECT dblink_connect('host=db user=u password=abc dbname=x')",
            "SELECT dblink_connect('host=db user=u password=*** dbname=x')",
        ),
        (
            "SELECT dblink_connect('postgres://u:abc@db/x')",
            "SELECT dblink_connect('postgres://u:***@db/x')",
        ),
    ] {
        assert_eq!(redact_sql_secrets(sql), expected);
    }
}

#[test]
fn leaves_ordinary_sql_untouched() {
    for sql in [
        "SELECT password FROM users WHERE name = 'ana'",
        "-- PASSWORD 'x'\nSELECT 'ñandú', 'a@b.com', 'https://x.io/p?q=1'",
        "",
    ] {
        assert_eq!(redact_sql_secrets(sql), sql);
    }
}
#[test]
fn masks_passwords_however_they_are_written() {
    for (sql, expected) in [
        (
            "ALTER ROLE ana PASSWORD 'clave",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD clave",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD \"clave\"",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD mi clave-1; ",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD 'it's mine'",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD 'cla'\n've' LOGIN",
            "ALTER ROLE ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE 'ana PASSWORD 'clave'",
            "ALTER ROLE 'ana PASSWORD '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD U&'clave' VALID UNTIL '2030-01-01'",
            "ALTER ROLE ana PASSWORD '***' VALID UNTIL '2030-01-01'",
        ),
        (
            "CREATE USER x IDENTIFIED BY clave",
            "CREATE USER x IDENTIFIED BY '***'",
        ),
        (
            "ALTER ROLE ana PASSWORD $$clave$$;",
            "ALTER ROLE ana PASSWORD '***';",
        ),
        (
            "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'u', password 'clave')",
            "CREATE USER MAPPING FOR a SERVER s OPTIONS (user 'u', password '***')",
        ),
        (
            "DO $$ BEGIN CREATE ROLE a PASSWORD 'clave'; END $$",
            "DO $$ BEGIN CREATE ROLE a PASSWORD '***'; END $$",
        ),
        (
            "UPDATE u SET password = 'clave' WHERE id = 1",
            "UPDATE u SET password = '***' WHERE id = 1",
        ),
        (
            "SELECT f(password => 'clave', a => 'b')",
            "SELECT f(password => '***', a => 'b')",
        ),
        (
            "SELECT dblink_connect('host=db password = clave user=u')",
            "SELECT dblink_connect('host=db password = *** user=u')",
        ),
        (
            "SELECT dblink_connect('host=db password=''mi cl\\''ave'' user=u')",
            "SELECT dblink_connect('host=db password=*** user=u')",
        ),
        (
            "SELECT dblink_connect(E'host=db password=\\'mi clave\\' user=u')",
            "SELECT dblink_connect(E'host=db password=*** user=u')",
        ),
        (
            "SELECT dblink_connect($$host=db password = 'mi clave' user=u$$)",
            "SELECT dblink_connect($$host=db password = '***' user=u$$)",
        ),
        (
            "SELECT dblink_connect('host=db password=a&b\"c user=u')",
            "SELECT dblink_connect('host=db password=*** user=u')",
        ),
        (
            "SELECT dblink_connect('postgres://u:cla/v''e@db/x?a=1&password=b&c=2')",
            "SELECT dblink_connect('postgres://u:***@db/x?a=1&password=***&c=2')",
        ),
        (
            "SELECT dblink_connect('host=db password=clave",
            "SELECT dblink_connect('host=db password='***'",
        ),
    ] {
        let masked = redact_sql_secrets(sql);
        assert_eq!(masked, expected, "{sql}");
        assert_eq!(redact_sql_secrets(&masked), expected, "again: {sql}");
    }
}

#[test]
fn queries_about_a_password_column_stay_as_they_are() {
    for sql in [
        "SELECT password FROM users",
        "SELECT id, password, name FROM users ORDER BY password DESC",
        "SELECT * FROM users WHERE password = ",
        "SELECT * FROM users WHERE password = '",
        "SELECT * FROM users WHERE password = ''",
        "SELECT * FROM users WHERE password = $1 AND name = 'ana'",
        "SELECT * FROM a JOIN b ON a.password = b.password WHERE a.x = 'y'",
        "SELECT password FROM users WHERE name = 'ana",
        "SELECT * FROM users WHERE password IS NULL OR name = 'password'",
        "CREATE TABLE users (id int, password text NOT NULL DEFAULT 'x', name text)",
        "CREATE FUNCTION f() RETURNS trigger AS $$ BEGIN IF NEW.password = OLD.password THEN \
         RETURN NEW; END IF; END $$ LANGUAGE plpgsql",
        "ALTER ROLE ana PASSWORD NULL;",
        "ALTER ROLE ana PASSWORD ",
        "SELECT 'https://x.io:80/a@b', 'ñ password', 'password='",
    ] {
        assert_eq!(redact_sql_secrets(sql), sql);
    }
}

#[test]
fn an_error_does_not_repeat_the_password() {
    for (sql, error) in [
        (
            "ALTER ROLE ana PASSWORD 'clave-1",
            "ERROR: unterminated quoted string at or near \"'clave-1\"",
        ),
        (
            "ALTER ROLE ana PASSWORD clave-1",
            "ERROR: syntax error at or near \"clave\"\nLINE 1: ALTER ROLE ana PASSWORD clave-1\n   ^",
        ),
        (
            "ALTER ROLE ana PASSWORD 12clave",
            "ERROR: trailing junk after numeric literal at or near \"12cl\" at character 25",
        ),
        (
            "ALTER ROLE ana PASSWORD Clave",
            "ERROR: error de sintaxis en o cerca de «clave»\nPOSITION: 25",
        ),
        (
            "ALTER ROLE ana PASSWORD 'it''s-clave'",
            "ERROR: la contraseña it's-clave es muy corta",
        ),
        (
            "ALTER ROLE ana PASSWORD 'cla've'",
            "near \"ALTER\": syntax error in ALTER ROLE ana PASSWORD 'cla've' at offset 0",
        ),
        (
            "SELECT dblink_connect('postgres://u:cl%61ve@db/x')",
            "could not connect to \"db\" with clave or cl%61ve",
        ),
        (
            "UPDATE u SET password = 'clave' WHERE id = 1",
            "Detalle: Key (password)=(clave) already exists.",
        ),
        // Already masked by a version that kept the error.
        (
            "ALTER ROLE ana PASSWORD '***'",
            "ERROR: unterminated quoted string at or near \"'cla\"ve\"",
        ),
        // Said by the server on its own.
        ("SELECT f()", "ERROR: could not connect: host=db password = clave user=u"),
        ("SELECT f()", "ERROR: bad url \"postgres://u:cla/ve@db/x\""),
        ("SELECT f()", "ERROR: x\nCONTEXT: SQL statement \"ALTER ROLE a PASSWORD 'clave'\""),
    ] {
        let shown = redact_sql_error(sql, error);
        let lower = shown.to_lowercase();
        assert!(shown.contains("***"), "{shown}");
        for piece in ["clave", "cla", "12c", "ve@", "'ve", "\"ve", "cl%"] {
            assert!(!lower.contains(piece), "{piece}: {shown}");
        }
    }
}

#[test]
fn ordinary_errors_stay_as_they_are() {
    for (sql, error) in [
        ("SELEC 1", "ERROR: syntax error at or near \"SELEC\""),
        (
            "SELECT password FROM usres",
            "ERROR: relation \"usres\" does not exist",
        ),
        (
            "ALTER ROLE ana PASSWORD 'a'",
            "ERROR: role \"ana\" does not exist\nDetalle: a, b",
        ),
        (
            "SELECT 1",
            "FATAL: password authentication failed for user \"ana\"\nSugerencia: don't",
        ),
    ] {
        assert_eq!(redact_sql_error(sql, error), error);
    }
}

#[test]
fn odd_input_never_panics() {
    let pieces = [
        "PASSWORD",
        "ALTER ROLE",
        "=",
        "'",
        "\"",
        "U&",
        "$$",
        "ñ",
        " ",
        "\\",
        "://",
        ":",
        "@",
        "E'",
    ];
    for a in pieces {
        for b in pieces {
            for c in pieces {
                for d in pieces {
                    let sql = format!("{a}{b}{c}{d}");
                    let _ = redact_sql_error(&sql, &sql);
                }
            }
        }
    }
    let _ = redact_sql_secrets(&"$a$ password $b$ ".repeat(2_000));
}
