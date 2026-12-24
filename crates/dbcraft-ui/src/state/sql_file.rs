use dbcraft_storage::ConsoleFile;

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Text of a `.sql` file ready for the editor, with what is needed to write it back the same.
#[derive(Debug, PartialEq, Eq)]
pub struct DecodedSql {
    pub text: String,
    pub bom: bool,
    pub crlf: bool,
}

/// `None` when the bytes are not valid UTF-8: guessing would damage the file when saving.
pub fn decode(bytes: &[u8]) -> Option<DecodedSql> {
    let bom = bytes.starts_with(BOM);
    let text = std::str::from_utf8(if bom { &bytes[BOM.len()..] } else { bytes }).ok()?;
    // With mixed line endings the text is kept as it is, so the untouched lines do not change.
    let pairs = text.matches("\r\n").count();
    let crlf =
        pairs > 0 && pairs == text.matches('\n').count() && pairs == text.matches('\r').count();
    Some(DecodedSql {
        text: if crlf {
            text.replace("\r\n", "\n")
        } else {
            text.to_string()
        },
        bom,
        crlf,
    })
}

pub fn encode(text: &str, bom: bool, crlf: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + BOM.len());
    if bom {
        bytes.extend_from_slice(BOM);
    }
    if crlf {
        bytes.extend_from_slice(text.replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend_from_slice(text.as_bytes());
    }
    bytes
}

/// FNV-1a. It only tells whether a file changed, and must be stable between versions because it
/// is remembered on disk.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// True when writing `text` would change the file as we last saw it.
pub fn differs(text: &str, file: &ConsoleFile) -> bool {
    fingerprint(&encode(text, file.bom, file.crlf)) != file.fingerprint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_utf8_file_is_written_back_byte_by_byte() {
        for bytes in [
            &b""[..],
            b"SELECT 1;\n",
            b"SELECT 1;\r\nSELECT 2;\r\n",
            b"\xEF\xBB\xBFSELECT 1;\r\n",
            "mezcla\r\nde\nfinales\r".as_bytes(),
            "año\n".as_bytes(),
        ] {
            let sql = decode(bytes).unwrap();
            assert_eq!(encode(&sql.text, sql.bom, sql.crlf), bytes);
        }
    }

    #[test]
    fn the_editor_only_sees_plain_line_breaks() {
        let sql = decode(b"\xEF\xBB\xBFa\r\nb").unwrap();
        assert_eq!(
            sql,
            DecodedSql {
                text: "a\nb".to_string(),
                bom: true,
                crlf: true
            }
        );
    }

    #[test]
    fn other_encodings_are_rejected() {
        assert_eq!(decode(b"a\xF1o"), None);
        assert_eq!(decode(b"\xFF\xFES\0E\0"), None);
    }
}
