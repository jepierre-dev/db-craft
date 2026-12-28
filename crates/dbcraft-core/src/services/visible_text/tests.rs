use super::*;

fn painted(text: &VisibleText) -> String {
    text.segments.iter().map(|s| s.text.as_ref()).collect()
}

fn sql(text: &str) -> (String, MarkCounts) {
    let visible = visible_sql(text, EngineKind::Postgres, |_| true);
    (painted(&visible), visible.counts)
}

fn counts(hidden: usize, undrawable: usize, foreign: usize) -> MarkCounts {
    MarkCounts {
        hidden,
        undrawable,
        foreign,
        accents: 0,
    }
}

#[test]
fn ordinary_sql_is_one_untouched_piece() {
    let text = "SELECT \"año\", 'Ωmega €' FROM niño -- привет\r\nWHERE\tñ = 1;\n";
    let visible = visible_sql(text, EngineKind::Postgres, |_| true);
    assert_eq!(visible.counts.total(), 0);
    let whole = VisibleSegment {
        text: Cow::Borrowed(text),
        mark: None,
        source: 0..text.len(),
    };
    assert_eq!(visible.segments, vec![whole]);
    assert!(visible_sql("", EngineKind::Postgres, |_| true)
        .segments
        .is_empty());
}

#[test]
fn each_marked_character_is_a_piece_with_its_place() {
    let visible = visible_sql("a\u{202e}b", EngineKind::Postgres, |_| true);
    let pieces: Vec<_> = visible
        .segments
        .iter()
        .map(|s| (s.text.as_ref(), s.mark, s.source.clone()))
        .collect();
    let expected = [
        ("a", None, 0..1),
        ("⟦U+202E⟧", Some(Mark::Hidden), 1..4),
        ("b", None, 4..5),
    ];
    assert_eq!(pieces, expected);
}

#[test]
fn what_cannot_be_seen_is_marked_everywhere() {
    let hidden = [
        '\0',
        '\u{1b}',
        '\u{7f}',
        '\u{85}',
        '\u{a0}',
        '\u{ad}',
        '\u{34f}',
        '\u{61c}',
        '\u{1680}',
        '\u{180e}',
        '\u{2003}',
        '\u{200b}',
        '\u{200d}',
        '\u{200f}',
        '\u{2028}',
        '\u{202e}',
        '\u{202f}',
        '\u{2060}',
        '\u{2066}',
        '\u{2800}',
        '\u{3000}',
        '\u{3164}',
        '\u{fe0f}',
        '\u{feff}',
        '\u{ffa0}',
        '\u{e0041}',
        '\u{e0100}',
    ];
    for c in hidden {
        let code = format!("⟦U+{:04X}⟧", u32::from(c));
        for (before, after) in [("a", "b"), ("'a", "b'"), ("\"a", "b\""), ("-- a", "b")] {
            let (text, found) = sql(&format!("{before}{c}{after}"));
            assert_eq!(text, format!("{before}{code}{after}"));
            assert_eq!(found, counts(1, 0, 0), "{code}");
        }
        let line = format!("a{c}b");
        assert_eq!(painted(&visible_line(&line, |_| true)), format!("a{code}b"));
    }
}

#[test]
fn only_a_return_without_its_line_break_is_marked() {
    assert_eq!(sql("-- a\r\nb").1.total(), 0);
    let (text, found) = sql("-- a\rDROP TABLE t\r");
    assert_eq!(text, "-- a⟦U+000D⟧DROP TABLE t⟦U+000D⟧");
    assert_eq!(found, counts(2, 0, 0));
}

/// Where a row is cut nobody would see how many there are, nor which ones.
#[test]
fn blanks_that_are_not_seen_are_marked_inside_quotes() {
    let shown = |text: &str| {
        let text = text.replace("[s]", "⟦U+0020⟧").replace("[t]", "⟦U+0009⟧");
        text.replace("[r]", "⟦U+000D⟧").replace("[n]", "⟦U+000A⟧")
    };
    let cases = [
        ("a  b", "a [s]b"),
        ("a   b c", "a [s][s]b c"),
        ("a\tb", "a[t]b"),
        ("a\t b", "a[t][s]b"),
        ("a \tb", "a [t]b"),
        (" a", "[s]a"),
        ("a ", "a[s]"),
        (" ", "[s]"),
        ("  ", "[s][s]"),
        ("año  ñ", "año [s]ñ"),
    ];
    let lines = [
        ("a\nb", "a[n]b"),
        ("a\r\nb", "a[r][n]b"),
        ("a \nb", "a [n]b"),
        ("a\n  b", "a[n][s][s]b"),
    ];
    let names = [
        ("\"", "\"", EngineKind::Postgres),
        ("\"", "\"", EngineKind::Sqlite),
        ("`", "`", EngineKind::Sqlite),
        ("[", "]", EngineKind::Sqlite),
    ];
    let strings = [
        ("'", "'", EngineKind::Postgres),
        ("'", "'", EngineKind::Sqlite),
        ("E'", "'", EngineKind::Postgres),
        ("$$", "$$", EngineKind::Postgres),
        ("$t$", "$t$", EngineKind::Postgres),
    ];
    let check = |(open, close, engine): (&str, &str, EngineKind), text: &str, expected: &str| {
        let sql = format!("a  =\t{open}{text}{close}  \r\n  , b");
        let visible = visible_sql(&sql, engine, |_| true);
        let whole = format!("a  =\t{open}{expected}{close}  \r\n  , b");
        assert_eq!(painted(&visible), whole, "{engine:?}");
        let marks = expected.matches('⟦').count();
        assert_eq!(visible.counts, counts(marks, 0, 0), "{sql:?}");
    };
    for quotes in names {
        for (text, expected) in cases.iter().chain(&lines) {
            check(quotes, text, &shown(expected));
        }
    }
    for quotes in strings {
        for (text, expected) in cases {
            check(quotes, text, &shown(expected));
        }
        // Of several lines, it is shown as it is written.
        for text in ["a\n  b\t\n", " a  b\r\n c "] {
            check(quotes, text, text);
        }
    }
}

/// A row can also be cut behind a sign, and then one space there is not seen either.
#[test]
fn one_space_after_a_sign_is_marked_in_a_long_piece() {
    for (before, after, is_marked) in [
        ("a,", "b".repeat(100), true),
        ("https://", "b".repeat(100), true),
        (&*format!("{}-", "a".repeat(50)), "b".repeat(20), true),
        (&*format!("{},", "a".repeat(20)), "b".repeat(20), false),
        // It would not be cut there without the space.
        ("a", "b".repeat(100), false),
    ] {
        for (open, close) in [("\"", "\""), ("'", "'")] {
            let (text, found) = sql(&format!("a = {open}{before} {after}{close}"));
            assert_eq!(text.contains("⟦U+0020⟧"), is_marked, "{text}");
            assert_eq!(found, counts(usize::from(is_marked), 0, 0));
        }
        // Outside the quotes it changes nothing.
        assert_eq!(sql(&format!("{before} {after}")).1.total(), 0);
    }
    let text = "'Calle 5, n.º 12, 3.º - 1.ª; Bogotá (ana@ejemplo.com, eva@ejemplo.com)'";
    assert_eq!(sql(text).1.total(), 0);
}

#[test]
fn the_layout_of_ordinary_sql_has_no_marks() {
    for engine in [EngineKind::Postgres, EngineKind::Sqlite] {
        for text in [
            "UPDATE  t\r\n\tSET a   = 'uno',\r\n\t    bb  = 'dos tres'  -- nota  larga\t\r\n",
            "INSERT INTO \"Número cuenta\"  (a,    b)\nVALUES ('x',  1),\n       ('yy', 2) ;  ",
            "/*  a\t\r\n  b */ DELETE FROM t WHERE a = '' AND \"b\" = 'it''s'  ",
            "a[1]  = 2",
        ] {
            let found = visible_sql(text, engine, |_| true).counts;
            assert_eq!(found.total(), 0, "{text:?}");
        }
    }
    // Without their closing quotes there is nothing to run, but it does not fail either.
    for text in ["'", "' ", "\" ", "$$ ", "$$", "E'", "[ ", "$a$ $a"] {
        for engine in [EngineKind::Postgres, EngineKind::Sqlite] {
            visible_sql(text, engine, |_| true);
        }
    }
}

#[test]
fn what_is_not_latin_is_marked_only_in_code() {
    // Cyrillic, Greek, a click, phonetic, full-width, mathematical, Kelvin, and a sign.
    for c in "аοǃɑａ𝐚\u{212a}\u{2264}".chars() {
        let code = format!("⟦U+{:04X}⟧", u32::from(c));
        for (before, after) in [("p", "g"), ("\"p", "g\""), ("'x' ", " 'y'")] {
            let (text, found) = sql(&format!("{before}{c}{after}"));
            assert_eq!(text, format!("{before}{code}{after}"));
            assert_eq!(found, counts(0, 0, 1), "{code}");
        }
        for text in [
            "'?'",
            "E'\\'?'",
            "$$a ? b$$",
            "$t$?$t$",
            "-- ?",
            "/* ? */ a",
        ] {
            let text = text.replace('?', &c.to_string());
            assert_eq!(sql(&text), (text.clone(), counts(0, 0, 0)));
        }
    }
}

#[test]
fn a_word_of_two_alphabets_is_marked_wherever_it_is() {
    // The first letter, the last one, both, Greek, full width and mathematics.
    for (word, expected) in [
        ("аdmin", "⟦U+0430⟧dmin"),
        ("admiп1", "admi⟦U+043F⟧1"),
        ("аdminа", "⟦U+0430⟧dmin⟦U+0430⟧"),
        ("rοot", "r⟦U+03BF⟧ot"),
        ("ａdmin", "⟦U+FF41⟧dmin"),
        ("𝐚dmin", "⟦U+1D41A⟧dmin"),
        ("ñо", "ñ⟦U+043E⟧"),
        ("K\u{4e7}ln", "K⟦U+04E7⟧ln"),
        ("M\u{3cb}nchen", "M⟦U+03CB⟧nchen"),
        ("NA\u{3aa}F", "NA⟦U+03AA⟧F"),
    ] {
        for around in ["'?'", "'hola ? 1'", "-- ?", "/* ? */ a", "$$?$$"] {
            let (text, found) = sql(&around.replace('?', word));
            assert_eq!(text, around.replace('?', expected));
            assert_eq!(found.foreign, expected.matches('⟦').count());
        }
        assert_eq!(painted(&visible_line(word, |_| true)), expected);
    }
    // Whole words of each alphabet, side by side or not, and what is written like this every day.
    for text in [
        "привет admin",
        "Москва-Madrid",
        "оса",
        "10 μm, 5 kΩ, Δt",
        "αβγ",
        "ａｂ",
    ] {
        assert_eq!(visible_line(text, |_| true).counts.total(), 0, "{text}");
        assert_eq!(sql(&format!("'{text}'")).1.total(), 0, "{text}");
    }
}

/// It would change which rows a comparison finds.
#[test]
fn a_sign_drawn_like_an_ordinary_one_is_marked_everywhere() {
    for c in "\u{375}\u{2010}\u{2212}\u{2024}\u{2236}\u{37e}\u{ff5b}\u{ff5d}\u{223c}".chars() {
        let code = format!("⟦U+{:04X}⟧", u32::from(c));
        for around in [
            "'a?b'",
            "'? 1'",
            "-- ?",
            "/* ? */ a",
            "$$?$$",
            "a ? b",
            "\"a?b\"",
        ] {
            let (text, found) = sql(&around.replace('?', &c.to_string()));
            assert_eq!(text, around.replace('?', &code));
            assert_eq!(found, counts(0, 0, 1), "{code}");
        }
        let line = format!("a {c}");
        assert_eq!(painted(&visible_line(&line, |_| true)), format!("a {code}"));
    }
    for text in ["1939–1945 — «sí» “no” ‘ya’ …", "a-b; c: ~{d}, e."] {
        assert_eq!(sql(&format!("-- {text}")).1.total(), 0, "{text}");
    }
}

#[test]
fn a_latin_letter_that_passes_for_another_is_marked_in_code() {
    for c in "ıƖƅſǆÐ\u{110}".chars() {
        let code = format!("ped⟦U+{:04X}⟧do", u32::from(c));
        assert_eq!(sql(&format!("ped{c}do")), (code, counts(0, 0, 1)));
        // In a text it can be Turkish.
        assert_eq!(sql(&format!("'ped{c}do'")).1.total(), 0);
    }
    assert_eq!(sql("año, señal, größe, œuvre, łódź").1.total(), 0);
}

/// Alone, on a letter, on another accent, on a sign or on a letter of its alphabet.
#[test]
fn an_accent_apart_from_its_letter_is_always_marked() {
    for (text, expected) in [
        ("c\u{311}.id", "c⟦U+0311⟧.id"),
        ("ma\u{301}s", "ma⟦U+0301⟧s"),
        ("e\u{302}\u{301}a", "e⟦U+0302⟧⟦U+0301⟧a"),
        ("\u{301}", "⟦U+0301⟧"),
        ("a =\u{338} 1", "a =⟦U+0338⟧ 1"),
        ("ñ\u{489}", "ñ⟦U+0489⟧"),
    ] {
        for around in ["?", "\"?\"", "'?'", "-- ?", "$$?$$"] {
            let (shown, found) = sql(&around.replace('?', text));
            assert_eq!(shown, around.replace('?', expected));
            let accents = expected.matches('⟦').count();
            assert_eq!((found.accents, found.total()), (accents, accents));
        }
        assert_eq!(painted(&visible_line(text, |_| true)), expected);
    }
    // Of the three categories, in other alphabets. The font does not matter.
    for c in "\u{5b8}\u{651}\u{93f}\u{94d}\u{e34}\u{20dd}\u{1d165}".chars() {
        let text = format!("'क{c}'");
        let found = visible_sql(&text, EngineKind::Postgres, |c| c != '\u{93f}').counts;
        assert_eq!((found.accents, found.total()), (1, 1), "{c:?}");
    }
    // A letter that already has them is one character. These are other signs.
    for text in ["á ñ ü ộ Å", "´ ^ ¨ ` ~"] {
        assert_eq!(sql(&format!("'{text}'")).1.total(), 0, "{text}");
    }
    // It does not hide that the letters are of two alphabets.
    assert_eq!(sql("'а\u{301}dmin'").0, "'⟦U+0430⟧⟦U+0301⟧dmin'");
}

#[test]
fn the_caller_says_what_the_font_can_draw() {
    let ascii = |c: char| {
        assert!(!matches!(c, '\t' | '\n' | '\r'));
        c.is_ascii()
    };
    let visible = visible_sql("'漢'\r\n\t'a'", EngineKind::Postgres, ascii);
    assert_eq!(painted(&visible), "'⟦U+6F22⟧'\r\n\t'a'");
    assert_eq!(visible.counts, counts(0, 1, 0));
    // An icon of the interface is not text, even if the font has it.
    assert_eq!(sql("'\u{e001}'").1, counts(0, 1, 0));
}

#[test]
fn a_line_cannot_imitate_the_ones_around_it() {
    let visible = visible_line("bien\r\n\tEntorno local, привет", |_| true);
    let expected = "bien⟦U+000D⟧⟦U+000A⟧⟦U+0009⟧Entorno local, привет";
    assert_eq!(painted(&visible), expected);
    assert_eq!(visible.counts, counts(3, 0, 0));
}

#[test]
fn control_characters_are_found_to_refuse_them() {
    assert_eq!(forbidden_control("a\tb\r\nc\rñ\u{202e}"), None);
    assert_eq!(forbidden_control("a\0b"), Some('\0'));
    assert_eq!(forbidden_control("a\u{9b}\0"), Some('\u{9b}'));
}

/// The longest SQL admitted, in the ways that give most work.
#[test]
fn a_long_text_is_read_once_and_nothing_is_lost() {
    let pieces = [
        "a", "\u{a0}", "а", "аa", "$", "$a", "$a-", "$a$", "'", "E'\\", "\"", "/*", "/**/",
        "-- ñ\n", "ñ;", "\r", "' ", "\"  ", "'\n ", " ", ", ",
    ];
    for piece in pieces {
        let text = piece.repeat(16_000 / piece.len());
        let mut asked = 0;
        let visible = visible_sql(&text, EngineKind::Postgres, |_| {
            asked += 1;
            true
        });
        assert!(asked <= text.chars().count());
        let mut end = 0;
        for segment in &visible.segments {
            assert_eq!(segment.source.start, end, "{piece}");
            end = segment.source.end;
            if segment.mark.is_none() {
                assert_eq!(segment.text, text[segment.source.clone()]);
            }
        }
        assert_eq!(end, text.len());
        let marked = visible.segments.iter().filter(|s| s.mark.is_some());
        assert_eq!(marked.count(), visible.counts.total());
    }
}

#[test]
#[ignore = "measures time"]
fn time_grows_with_the_length() {
    for piece in ["a", "\u{a0}", "а", "$a-", "$a", "E'\\", "/*", "ñ;"] {
        let times = [16_000, 160_000, 1_600_000].map(|size| {
            let text = piece.repeat(size / piece.len());
            let start = std::time::Instant::now();
            std::hint::black_box(visible_sql(&text, EngineKind::Postgres, |_| true));
            start.elapsed()
        });
        println!("{piece:?}: {times:?}");
    }
    // One string with all the blanks, one that keeps its layout, and a name.
    for (open, piece) in [("'", " "), ("'\n", " "), ("\"", "\t"), ("'", ", ")] {
        let times = [16_000, 160_000, 1_600_000].map(|size| {
            let text = format!("{open}{}{}", piece.repeat(size), &open[..1]);
            let start = std::time::Instant::now();
            std::hint::black_box(visible_sql(&text, EngineKind::Postgres, |_| true));
            start.elapsed()
        });
        println!("{open:?} and {piece:?}: {times:?}");
    }
}
