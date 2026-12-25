//! Reading the arguments of a tool by its definition.

use hawk_model::json::Json;

use super::define::{Kind, Tool};
use super::output::quoted;

/// FILETIME ticks of one second.
const TICKS_PER_SECOND: u64 = 10_000_000;
/// The first year of FILETIME.
const FIRST_YEAR: u64 = 1601;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Text(String),
    Number(u64),
    /// FILETIME ticks.
    Time(u64),
}

/// The checked arguments of one call, with the defaults of those that were not given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Values(Vec<(&'static str, Value)>);

impl Values {
    fn value(&self, name: &str) -> Option<&Value> {
        self.0.iter().find(|(key, _)| *key == name).map(|(_, v)| v)
    }

    pub(super) fn text(&self, name: &str) -> Option<&str> {
        match self.value(name) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    pub(super) fn number(&self, name: &str) -> Option<u64> {
        match self.value(name) {
            Some(&Value::Number(number)) => Some(number),
            _ => None,
        }
    }

    pub(super) fn time(&self, name: &str) -> Option<u64> {
        match self.value(name) {
            Some(&Value::Time(ticks)) => Some(ticks),
            _ => None,
        }
    }

    /// The most entries to list.
    pub(super) fn limit(&self) -> usize {
        self.number("limit")
            .and_then(|limit| usize::try_from(limit).ok())
            .unwrap_or(1)
    }
}

/// Checks the arguments of a call. The message of an error says how to correct them.
pub(super) fn read(tool: &Tool, arguments: &Json) -> Result<Values, String> {
    let Json::Object(given) = arguments else {
        return Err("the arguments must be a JSON object".to_string());
    };
    for (index, (name, _)) in given.iter().enumerate() {
        if !tool.params.iter().any(|param| param.name == name) {
            let known: Vec<&str> = tool.params.iter().map(|param| param.name).collect();
            let known = if known.is_empty() {
                "no arguments".to_string()
            } else {
                known.join(", ")
            };
            let name = quoted(name);
            return Err(format!(
                "unknown argument {name}; {} takes {known}",
                tool.name
            ));
        }
        if given.iter().take(index).any(|(earlier, _)| earlier == name) {
            return Err(format!("the argument \"{name}\" is given twice"));
        }
    }

    let mut values = Values::default();
    for param in tool.params {
        // Some models write null for what they leave out.
        let value = match arguments.get(param.name).filter(|v| **v != Json::Null) {
            Some(value) => read_value(param.kind, value)
                .map_err(|reason| format!("the argument \"{}\" {reason}", param.name))?,
            None if param.required => {
                return Err(format!("the argument \"{}\" is missing", param.name));
            }
            None => match param.kind {
                Kind::Number {
                    default: Some(number),
                    ..
                } => Value::Number(number),
                Kind::Choice(options) => match options.first() {
                    Some(first) => Value::Text((*first).to_string()),
                    None => continue,
                },
                _ => continue,
            },
        };
        values.0.push((param.name, value));
    }
    Ok(values)
}

fn read_value(kind: Kind, value: &Json) -> Result<Value, String> {
    match kind {
        Kind::Text { min, max } => {
            let text = text(value)?;
            let length = text.chars().count();
            if length < min {
                Err("must not be empty".to_string())
            } else if length > max {
                Err(format!("must have at most {max} characters"))
            } else {
                Ok(Value::Text(text.to_string()))
            }
        }
        Kind::Number { min, max, .. } => integer(value)
            .and_then(|number| u64::try_from(number).ok())
            .filter(|number| (min..=max).contains(number))
            .map(Value::Number)
            .ok_or_else(|| format!("must be an integer from {min} to {max}")),
        Kind::Time => time(text(value)?).map(Value::Time).ok_or_else(|| {
            "must be a date from 1601 on in UTC, as YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ".to_string()
        }),
        Kind::Choice(options) => {
            let text = text(value)?;
            if options.contains(&text) {
                Ok(Value::Text(text.to_string()))
            } else {
                Err(format!("must be one of: {}", options.join(", ")))
            }
        }
    }
}

fn text(value: &Json) -> Result<&str, String> {
    match value {
        Json::String(text) => Ok(text),
        _ => Err("must be a string".to_string()),
    }
}

/// An integer, also one written like `30.0`.
fn integer(value: &Json) -> Option<i128> {
    /// Up to here every integer has its own `f64`.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    match value {
        Json::Int(number) => Some(*number),
        Json::Float(number) if number.fract() == 0.0 && number.abs() <= EXACT => {
            Some(*number as i128)
        }
        _ => None,
    }
}

/// The FILETIME ticks of `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ`.
fn time(text: &str) -> Option<u64> {
    let (date, time) = match text.split_once('T') {
        Some((date, time)) => (date, time.strip_suffix('Z')?),
        None => (text, "00:00:00"),
    };
    let [year, month, day] = numbers(date, '-', [4, 2, 2])?;
    let [hour, minute, second] = numbers(time, ':', [2, 2, 2])?;
    let is_leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    let month_days = |month| match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if year < FIRST_YEAR
        || !(1..=12).contains(&month)
        || !(1..=month_days(month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let years = year.checked_sub(FIRST_YEAR)?;
    // 1601 begins a cycle of 400 years, so the leap days before a year are these.
    let mut days = years * 365 + years / 4 - years / 100 + years / 400;
    days += (1..month).map(month_days).sum::<u64>() + (day - 1);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    seconds.checked_mul(TICKS_PER_SECOND)
}

/// Three numbers with exactly these counts of digits.
fn numbers(text: &str, separator: char, digits: [usize; 3]) -> Option<[u64; 3]> {
    let mut parts = text.split(separator);
    let mut numbers = [0; 3];
    for (number, digits) in numbers.iter_mut().zip(digits) {
        let part = parts.next()?;
        if part.len() != digits || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

#[cfg(test)]
mod tests {
    use hawk_model::format::filetime_iso8601;
    use hawk_model::json::Json;

    use super::super::define::{MAX_LIMIT, TOOLS};
    use super::*;

    fn tool(name: &str) -> &'static Tool {
        TOOLS.iter().find(|tool| tool.name == name).expect("a tool")
    }

    /// A value that a schema allows, at its lower or upper end.
    fn sample(schema: &Json, upper: bool) -> Json {
        let limit = |low, high| match schema.get(if upper { high } else { low }) {
            Some(Json::Int(limit)) => Some(*limit),
            _ => None,
        };
        if let Some(Json::Array(options)) = schema.get("enum") {
            let option = if upper {
                options.last()
            } else {
                options.first()
            };
            return option.expect("an option").clone();
        }
        if schema.get("pattern").is_some() {
            let text = if upper {
                "9999-12-31T23:59:59Z"
            } else {
                "1601-01-01"
            };
            return text.into();
        }
        match schema.get("type") {
            Some(Json::String(kind)) if kind == "integer" => {
                Json::Int(limit("minimum", "maximum").expect("a range"))
            }
            Some(Json::String(kind)) if kind == "string" => {
                let length = limit("minLength", "maxLength").expect("a length");
                "x".repeat(usize::try_from(length).expect("small")).into()
            }
            other => panic!("unexpected type {other:?}"),
        }
    }

    /// `sample`, one step outside of the range, if there is an outside.
    fn outside(schema: &Json, upper: bool) -> Json {
        match sample(schema, upper) {
            Json::Int(number) => Json::Int(if upper { number + 1 } else { number - 1 }),
            Json::String(text) if schema.get("maxLength").is_some() && upper => {
                format!("{text}x").into()
            }
            _ => Json::Bool(true),
        }
    }

    #[test]
    fn the_schemas_and_the_reader_agree() {
        for tool in TOOLS {
            let json = tool.to_json();
            let schema = json.get("inputSchema").expect("a schema");
            assert_eq!(schema.get("additionalProperties"), Some(&Json::Bool(false)));
            let Some(Json::Object(properties)) = schema.get("properties") else {
                panic!("{}: no properties", tool.name);
            };
            let Some(Json::Array(required)) = schema.get("required") else {
                panic!("{}: no list of required ones", tool.name);
            };
            let names: Vec<&str> = properties.iter().map(|(name, _)| name.as_str()).collect();
            let params: Vec<&str> = tool.params.iter().map(|param| param.name).collect();
            assert_eq!(names, params);

            for upper in [false, true] {
                let all: Vec<_> = properties
                    .iter()
                    .map(|(name, schema)| (name.clone(), sample(schema, upper)))
                    .collect();
                let values = read(tool, &Json::Object(all.clone())).expect(tool.name);
                assert_eq!(values.0.len(), properties.len(), "{}", tool.name);
                for (index, (name, schema)) in properties.iter().enumerate() {
                    let mut wrong = all.clone();
                    wrong[index].1 = outside(schema, upper);
                    let error = read(tool, &Json::Object(wrong)).expect_err(name);
                    assert!(error.contains(name.as_str()), "{error}");

                    let mut without = all.clone();
                    without.remove(index);
                    let is_required = required.contains(&name.as_str().into());
                    let result = read(tool, &Json::Object(without));
                    assert_eq!(result.is_err(), is_required, "{}: {name}", tool.name);
                    // The default in the schema is the one that is used.
                    if let (Ok(values), Some(default)) = (result, schema.get("default")) {
                        let used = match values.value(name) {
                            Some(Value::Number(number)) => Json::from(*number),
                            Some(Value::Text(text)) => text.as_str().into(),
                            other => panic!("{other:?}"),
                        };
                        assert_eq!(used, *default);
                    }
                }
            }
        }
    }

    #[test]
    fn unknown_and_repeated_arguments_are_named() {
        let error = read(tool("close_scan"), &Json::object([("scanid", "a".into())]));
        assert_eq!(
            error,
            Err("unknown argument \"scanid\"; close_scan takes scan_id".to_string())
        );
        let error =
            read(tool("list_drives"), &Json::object([("x", Json::Null)])).expect_err("unknown");
        assert!(error.ends_with("list_drives takes no arguments"), "{error}");
        let twice = Json::object([("scan_id", "a".into()), ("scan_id", "b".into())]);
        let error = read(tool("close_scan"), &twice).expect_err("twice");
        assert!(error.contains("twice"), "{error}");
        assert!(read(tool("close_scan"), &Json::Null).is_err());
        let error = read(tool("close_scan"), &Json::object([])).expect_err("missing");
        assert!(error.contains("\"scan_id\" is missing"), "{error}");
    }

    #[test]
    fn integers_may_be_written_as_floats_and_null_means_absent() {
        let limit = |value: Json| {
            let arguments = Json::object([("scan_id", "a".into()), ("limit", value)]);
            read(tool("list_folder"), &arguments).map(|values| values.limit())
        };
        assert_eq!(limit(Json::Float(7.0)), Ok(7));
        assert_eq!(limit(Json::Null), Ok(30));
        assert_eq!(limit(Json::from(MAX_LIMIT)), Ok(500));
        for wrong in [
            Json::Float(7.5),
            Json::Float(f64::NAN),
            Json::Float(f64::INFINITY),
            Json::Float(-1.0),
            Json::Int(i128::MAX),
            Json::Int(0),
            "7".into(),
        ] {
            assert!(limit(wrong.clone()).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn times_are_read_strictly() {
        assert_eq!(time("1601-01-01"), Some(0));
        for text in [
            "1601-03-01T00:00:00Z",
            "1700-03-01T00:00:00Z",
            "1999-12-31T23:59:59Z",
            "2000-02-29T12:00:00Z",
            "2100-03-01T00:00:01Z",
            "2026-12-25T10:04:00Z",
            "9999-12-31T23:59:59Z",
        ] {
            let ticks = time(text).expect(text);
            assert_eq!(filetime_iso8601(ticks).as_deref(), Some(text));
        }
        assert_eq!(time("2026-12-25"), time("2026-12-25T00:00:00Z"));
        for wrong in [
            "",
            "2026",
            "1600-12-31",
            "2026-13-01",
            "2026-00-01",
            "2026-02-29",
            "1900-02-29",
            "2026-04-31",
            "2026-01-00",
            "2026-1-01",
            "+026-01-01",
            "2026-01-01-01",
            "2026-01-01T",
            "2026-01-01T00:00:00",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:60:00Z",
            "2026-01-01T00:00:60Z",
            "2026-01-01 00:00:00Z",
            " 2026-01-01",
            "２０２６-01-01",
        ] {
            assert_eq!(time(wrong), None, "{wrong}");
        }
    }
}
