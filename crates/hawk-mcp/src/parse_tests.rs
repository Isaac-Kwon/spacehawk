use hawk_model::json::Json;

use super::{MAX_DEPTH, parse};
use crate::test_rng::Rng;

#[track_caller]
fn string(text: &str, expected: &str) {
    assert_eq!(parse(text), Ok(Json::from(expected)), "{text}");
}

#[test]
fn values() {
    assert_eq!(parse(" null\r\n"), Ok(Json::Null));
    assert_eq!(parse("true"), Ok(Json::Bool(true)));
    assert_eq!(parse("false"), Ok(Json::Bool(false)));
    assert_eq!(parse("[ ]"), Ok(Json::Array(vec![])));
    assert_eq!(parse("{\t}"), Ok(Json::Object(vec![])));
    assert_eq!(
        parse(r#" { "a" : [ 1 , "x" ] , "b" : { "c" : null } } "#),
        Ok(Json::object([
            ("a", Json::Array(vec![Json::Int(1), "x".into()])),
            ("b", Json::object([("c", Json::Null)])),
        ]))
    );
}

#[test]
fn numbers() {
    assert_eq!(parse("0"), Ok(Json::Int(0)));
    assert_eq!(
        parse("-0").map(|zero| zero.to_string()),
        Ok("-0".to_string())
    );
    assert_eq!(
        parse("18446744073709551615"),
        Ok(Json::Int(u64::MAX.into()))
    );
    for value in [i128::MIN, i128::MAX] {
        assert_eq!(parse(&value.to_string()), Ok(Json::Int(value)));
    }
    assert_eq!(parse(&"9".repeat(40)), Ok(Json::Float(1e40)));
    assert_eq!(parse("1.0"), Ok(Json::Float(1.0)));
    assert_eq!(parse("-1.5e+2"), Ok(Json::Float(-150.0)));
    assert_eq!(parse("2E-1"), Ok(Json::Float(0.2)));
    assert_eq!(parse("1e-999"), Ok(Json::Float(0.0)));
    assert!(parse("1e999").is_err());
    assert!(parse("-1e999").is_err());
    assert!(parse(&"9".repeat(400)).is_err());
}

#[test]
fn strings() {
    string(r#""\"\\\/\b\f\n\r\t""#, "\"\\/\u{8}\u{c}\n\r\t");
    string(r#""\u0041\u00e9\uD55c\u0000""#, "A\u{e9}한\0");
    string("\"한글 \u{1f600} \u{7f}\"", "한글 \u{1f600} \u{7f}");
    string(r#""\ud83d\ude00""#, "\u{1f600}");
}

#[test]
fn lone_surrogates_are_replaced() {
    string(r#""\ud83d""#, "\u{fffd}");
    string(r#""\ude00x""#, "\u{fffd}x");
    string(r#""\ud83dA""#, "\u{fffd}A");
    string(r#""\ud83d\n""#, "\u{fffd}\n");
    string(r#""\ud83d\u0041""#, "\u{fffd}A");
    string(r#""\ud83d\ud83d\ude00""#, "\u{fffd}\u{1f600}");
}

#[test]
fn what_is_not_json() {
    for text in [
        "",
        " ",
        "nul",
        "nulll",
        "True",
        "NaN",
        "Infinity",
        "'a'",
        "1 2",
        "{} x",
        "[1,]",
        "[,1]",
        "[1 2]",
        "[1",
        "[",
        "]",
        "{",
        "{\"a\"",
        "{\"a\":",
        "{\"a\":1",
        "{\"a\":1,}",
        "{\"a\" 1}",
        "{a:1}",
        "{1:1}",
        "[1}",
        "01",
        "-01",
        "+1",
        "-",
        ".5",
        "1.",
        "1.e1",
        "1e",
        "1e+",
        "0x1",
        "\"",
        "\"a",
        "\"\\",
        "\"\\x\"",
        "\"\\u12\"",
        "\"\\u12g4\"",
        "\"\\u+123\"",
        "\"\n\"",
        "\"\t\"",
        "\"\0\"",
        "// x\n1",
        "\u{a0}1",
        "\u{feff}1",
    ] {
        assert!(parse(text).is_err(), "{text:?}");
    }
}

#[test]
fn nesting_is_limited() {
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(parse(&nested(MAX_DEPTH)).is_ok());
    assert!(parse(&nested(MAX_DEPTH + 1)).is_err());
    assert!(parse(&"[".repeat(1_000_000)).is_err());
    assert!(parse(&"{\"a\":".repeat(1_000_000)).is_err());
}

#[test]
fn the_last_of_equal_keys_counts() {
    assert_eq!(
        parse(r#"{"a":1,"b":2,"\u0061":3,"c":4,"a":5}"#),
        Ok(Json::object([
            ("b", Json::Int(2)),
            ("c", Json::Int(4)),
            ("a", Json::Int(5)),
        ]))
    );
}

/// With quadratic time this would take minutes.
#[test]
fn huge_objects() {
    let entries: Vec<String> = (0..200_000)
        .map(|i| format!("\"{}\":{i}", i % 150_000))
        .collect();
    let Ok(Json::Object(entries)) = parse(&format!("{{{}}}", entries.join(","))) else {
        panic!("no object");
    };
    assert_eq!(entries.len(), 150_000);
}

fn random_value(rng: &mut Rng, depth: usize) -> Json {
    match rng.below(if depth < 5 { 8 } else { 6 }) {
        0 => Json::Null,
        1 => Json::Bool(rng.below(2) == 0),
        2 => Json::Int((i128::from(rng.next()) << 64) | i128::from(rng.next())),
        3 => Json::Int(i128::from(rng.next())),
        4 => Json::Float(f64::from_bits(rng.next())),
        5 => Json::String(random_text(rng)),
        6 => Json::Array(
            (0..rng.below(5))
                .map(|_| random_value(rng, depth + 1))
                .collect(),
        ),
        _ => Json::Object(
            (0..rng.below(5))
                .map(|i| {
                    (
                        format!("{i}{}", random_text(rng)),
                        random_value(rng, depth + 1),
                    )
                })
                .collect(),
        ),
    }
}

fn random_text(rng: &mut Rng) -> String {
    (0..rng.below(8))
        .filter_map(|_| {
            let limit = [0x20, 0x80, 0x1000, 0x11_0000][rng.below(4)];
            char::from_u32(rng.below(limit) as u32)
        })
        .collect()
}

#[test]
fn random_and_damaged_values() {
    let seed = 0x5EED_0A01;
    println!("seed: {seed:#x}");
    let mut rng = Rng::new(seed);
    for case in 0..5_000 {
        let text = random_value(&mut rng, 0).to_string();
        // Compared as text, because a float that is not finite is written as null.
        let read = parse(&text).unwrap_or_else(|e| panic!("case {case}: {e}: {text}"));
        assert_eq!(read.to_string(), text, "case {case}");

        let mut bytes = text.into_bytes();
        for _ in 0..=rng.below(3) {
            rng.damage(&mut bytes);
        }
        let damaged = String::from_utf8_lossy(&bytes);
        if let Ok(value) = parse(&damaged) {
            let again = value.to_string();
            let read = parse(&again).map(|value| value.to_string());
            assert_eq!(read, Ok(again), "case {case}: {damaged}");
        }
    }
}
