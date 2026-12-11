//! A JSON value that keeps the order of object keys, for files Pulso edits but does not own
//! (`~/.claude/settings.json`). `serde_json::Value` sorts keys (the workspace does not turn on
//! its `preserve_order` feature, which would add a dependency), and a user's settings file
//! should come back with its keys where the user put them.
//!
//! [`Style`] remembers how the file was written (indent, line ends, final newline, byte order
//! mark) so that it is written back the same way.

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::Number;
use serde_json::ser::PrettyFormatter;

/// A JSON value; objects keep their keys in file order (duplicates included).
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, exactly as serde_json reads it.
    Number(Number),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object, in file order.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// An empty object.
    pub fn object() -> Self {
        Self::Object(Vec::new())
    }

    /// A string value.
    pub fn string(text: &str) -> Self {
        Self::String(text.to_string())
    }

    /// The text of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// The items of an array.
    pub fn as_array(&self) -> Option<&Vec<Json>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The items of an array, to change them.
    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Json>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The entries of an object.
    pub fn as_object(&self) -> Option<&Vec<(String, Json)>> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    /// The entries of an object, to change them.
    pub fn as_object_mut(&mut self) -> Option<&mut Vec<(String, Json)>> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    /// The value of the last `key` of an object (JSON parsers keep the last duplicate).
    pub fn get(&self, key: &str) -> Option<&Json> {
        let entries = self.as_object()?;
        entries
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// The value of the last `key` of an object, to change it.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        let entries = self.as_object_mut()?;
        let found = entries.iter_mut().rev().find(|(name, _)| name == key);
        found.map(|(_, value)| value)
    }

    /// Sets `key` of an object: replaces the last existing value in place, or appends the key
    /// at the end. Does nothing on a value that is not an object.
    pub fn set(&mut self, key: &str, value: Json) {
        if let Some(slot) = self.get_mut(key) {
            *slot = value;
        } else if let Some(entries) = self.as_object_mut() {
            entries.push((key.to_string(), value));
        }
    }

    /// Removes every `key` of an object; true when one was there.
    pub fn remove(&mut self, key: &str) -> bool {
        let Some(entries) = self.as_object_mut() else {
            return false;
        };
        let before = entries.len();
        entries.retain(|(name, _)| name != key);
        entries.len() != before
    }

    /// Parses JSON text (one value, surrounding white space allowed).
    pub fn parse(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(number) => number.serialize(serializer),
            Self::String(text) => serializer.serialize_str(text),
            Self::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Json, E> {
        Ok(Json::Bool(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Json, E> {
        Ok(Json::Number(value.into()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Json, E> {
        Ok(Json::Number(value.into()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Json, E> {
        Number::from_f64(value)
            .map(Json::Number)
            .ok_or_else(|| E::custom("a number that is not finite"))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Json, E> {
        Ok(Json::String(value.to_string()))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Json, E> {
        Ok(Json::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<Json>()? {
            items.push(item);
        }
        Ok(Json::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
        let mut entries = Vec::new();
        while let Some((key, value)) = map.next_entry::<String, Json>()? {
            entries.push((key, value));
        }
        Ok(Json::Object(entries))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}

/// How a JSON file was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    /// One level of indentation (two spaces when the file shows none).
    pub indent: String,
    /// Lines end with `\r\n`.
    pub crlf: bool,
    /// The file ends with a line break.
    pub final_newline: bool,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            indent: "  ".to_string(),
            crlf: false,
            final_newline: true,
            bom: false,
        }
    }
}

impl Style {
    /// Reads the style of `text` (the whole file, mark included).
    pub fn of(text: &str) -> Self {
        let bom = text.starts_with('\u{feff}');
        let indent = text
            .lines()
            .skip(1)
            .map(|line| {
                let width = line.len() - line.trim_start_matches([' ', '\t']).len();
                &line[..width]
            })
            .find(|indent| !indent.is_empty())
            .unwrap_or("  ")
            .to_string();
        let trimmed = text.trim_end_matches([' ', '\t']);
        Self {
            indent,
            crlf: text.contains("\r\n"),
            final_newline: trimmed.ends_with('\n') || text.trim().is_empty(),
            bom,
        }
    }

    /// Writes `value` in this style.
    pub fn write(&self, value: &Json) -> Result<String, serde_json::Error> {
        let mut bytes = Vec::new();
        let formatter = PrettyFormatter::with_indent(self.indent.as_bytes());
        let mut serializer = serde_json::Serializer::with_formatter(&mut bytes, formatter);
        value.serialize(&mut serializer)?;
        // serde_json writes valid UTF-8 only.
        let mut text = String::from_utf8(bytes).unwrap_or_default();
        if self.final_newline {
            text.push('\n');
        }
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        if self.bom {
            text.insert(0, '\u{feff}');
        }
        Ok(text)
    }
}

/// Parses a whole file: the byte order mark is skipped.
pub fn parse_file(text: &str) -> Result<Json, serde_json::Error> {
    Json::parse(text.strip_prefix('\u{feff}').unwrap_or(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_their_order_and_values_round_trip() {
        let text = r#"{"zeta":1,"alpha":{"b":[1,2.5,-3,"x",null,true],"a":{}},"mid":[],"big":18446744073709551615,"e":1e3,"u":"é\n\"q\""}"#;
        let value = Json::parse(text).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys, ["zeta", "alpha", "mid", "big", "e", "u"]);
        let back = serde_json::to_string(&value).unwrap();
        let expected = text.replace("1e3", "1000.0");
        assert_eq!(back, expected);
        assert_eq!(Json::parse(&back).unwrap(), Json::parse(&expected).unwrap());
    }

    #[test]
    fn duplicate_keys_are_kept_and_the_last_one_counts() {
        let mut value = Json::parse(r#"{"a":1,"b":2,"a":3}"#).unwrap();
        assert_eq!(value.get("a"), Some(&Json::Number(3.into())));
        value.set("a", Json::Bool(true));
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            r#"{"a":1,"b":2,"a":true}"#
        );
        assert!(value.remove("a"));
        assert_eq!(serde_json::to_string(&value).unwrap(), r#"{"b":2}"#);
        assert!(!value.remove("a"));
    }

    #[test]
    fn set_appends_new_keys_at_the_end() {
        let mut value = Json::parse(r#"{"b":1,"a":2}"#).unwrap();
        value.set("c", Json::string("x"));
        value.set("b", Json::Null);
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            r#"{"b":null,"a":2,"c":"x"}"#
        );
        let mut not_object = Json::Array(Vec::new());
        not_object.set("a", Json::Null);
        assert_eq!(not_object, Json::Array(Vec::new()));
    }

    #[test]
    fn invalid_text_is_an_error() {
        for text in [
            "",
            "{",
            "{\"a\":}",
            "{} {}",
            "// comment\n{}",
            "{\"a\":1,}",
            "NaN",
        ] {
            assert!(Json::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn the_style_of_a_file_is_kept() {
        let two = "{\n  \"a\": [\n    1\n  ],\n  \"b\": {}\n}\n";
        let style = Style::of(two);
        assert_eq!(style, Style::default());
        assert_eq!(style.write(&parse_file(two).unwrap()).unwrap(), two);

        let four_crlf = "\u{feff}{\r\n    \"a\": true,\r\n    \"b\": []\r\n}";
        let style = Style::of(four_crlf);
        assert_eq!(style.indent, "    ");
        assert!(style.crlf && style.bom && !style.final_newline);
        assert_eq!(
            style.write(&parse_file(four_crlf).unwrap()).unwrap(),
            four_crlf
        );

        let tabs = "{\n\t\"a\": 1\n}\n";
        assert_eq!(Style::of(tabs).indent, "\t");
        assert_eq!(
            Style::of(tabs).write(&parse_file(tabs).unwrap()).unwrap(),
            tabs
        );

        let one_line = "{\"a\":1}";
        let style = Style::of(one_line);
        assert_eq!(style.indent, "  ");
        assert!(!style.final_newline);
    }
}
