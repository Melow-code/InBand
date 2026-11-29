//! Adds and removes one member of a JSON object in a text, and keeps every other byte.
//!
//! `~/.claude.json` is the file of Claude Code, with its own format: a rewrite would change all of it.

use std::ops::Range;

/// A member of an object: the range of its key with its value.
struct Member {
    key: String,
    whole: Range<usize>,
    value: Range<usize>,
}

/// The index of the first byte at or after `at` that is not a space of JSON.
fn skip_space(text: &str, at: usize) -> usize {
    let space = |byte: &u8| b" \t\r\n".contains(byte);
    at + text.as_bytes()[at..]
        .iter()
        .take_while(|b| space(b))
        .count()
}

/// The end of the JSON value that starts at `at`. The text is valid JSON.
fn value_end(text: &str, at: usize) -> Option<usize> {
    let mut stream = serde_json::Deserializer::from_str(text.get(at..)?)
        .into_iter::<&serde_json::value::RawValue>();
    let length = stream.next()?.ok()?.get().len();
    Some(at + length)
}

/// The members of the object at `at`, and the index of its closing brace.
fn members(text: &str, at: usize) -> Option<(Vec<Member>, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    let mut found = Vec::new();
    let mut next = skip_space(text, at + 1);
    if bytes.get(next) == Some(&b'}') {
        return Some((found, next));
    }
    loop {
        let key_end = value_end(text, next)?;
        let key: String = serde_json::from_str(text.get(next..key_end)?).ok()?;
        let colon = skip_space(text, key_end);
        if bytes.get(colon) != Some(&b':') {
            return None;
        }
        let start = skip_space(text, colon + 1);
        let end = value_end(text, start)?;
        found.push(Member {
            key,
            whole: next..end,
            value: start..end,
        });
        let after = skip_space(text, end);
        match bytes.get(after) {
            Some(b',') => next = skip_space(text, after + 1),
            Some(b'}') => return Some((found, after)),
            _ => return None,
        }
    }
}

/// The index of the object at `path`, from the object of the whole text.
fn object(text: &str, path: &[&str]) -> Option<usize> {
    let mut at = skip_space(text, 0);
    for name in path {
        let (members, _) = members(text, at)?;
        at = members.iter().find(|m| m.key == *name)?.value.start;
    }
    (text.as_bytes().get(at) == Some(&b'{')).then_some(at)
}

/// Adds a member as the last of the object at `path`. `None` when there is no such object, when it
/// has the member, or when the text is not JSON.
pub(crate) fn add(text: &str, path: &[&str], key: &str, value: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let at = object(text, path)?;
    let (members, close) = members(text, at)?;
    if members.iter().any(|member| member.key == key) {
        return None;
    }
    let name = serde_json::Value::String(key.to_owned());
    let (from, to, added) = if let (Some(first), Some(last)) = (members.first(), members.last()) {
        // The space before the first member is the one before each.
        let space = &text[at + 1..first.whole.start];
        let colon = if space.contains('\n') { ": " } else { ":" };
        (
            last.whole.end,
            last.whole.end,
            format!(",{space}{name}{colon}{value}"),
        )
    } else {
        // Nothing of an empty object is lost: the removal leaves it without spaces.
        (at + 1, close, format!("{name}:{value}"))
    };
    Some(format!("{}{added}{}", &text[..from], &text[to..]))
}

/// Removes a member of the object at `path`: the reverse of [`add`]. `None` when there is none.
pub(crate) fn remove(text: &str, path: &[&str], key: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let (members, _) = members(text, object(text, path)?)?;
    let index = members.iter().position(|member| member.key == key)?;
    let member = &members[index].whole;
    let range = if index > 0 {
        members[index - 1].whole.end..member.end
    } else if let Some(next) = members.get(1) {
        member.start..next.whole.start
    } else {
        member.clone()
    };
    Some(format!("{}{}", &text[..range.start], &text[range.end..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER: &str = r#"{"command":"/b","args":["shim"]}"#;

    #[test]
    fn a_member_comes_out_as_it_went_in() {
        for text in [
            "{\n  \"a\": 1.50,\n  \"mcpServers\": {\n    \"x\": { \"n\" : 1e3 }\n  },\n  \"z\": [1,2]\n}\n",
            r#"{"mcpServers":{"x":{}},"e":"é } { \" ,"}"#,
            "{\r\n\t\"mcpServers\" :\r\n\t{\r\n\t\t\"y\" : null\r\n\t}\r\n}",
            r#"{"mcpServers":{}}"#,
        ] {
            let added = add(text, &["mcpServers"], "inband", SERVER).unwrap();
            let value: serde_json::Value = serde_json::from_str(&added).unwrap();
            assert_eq!(value["mcpServers"]["inband"]["command"], "/b", "{added}");
            assert_eq!(remove(&added, &["mcpServers"], "inband").unwrap(), text);
        }
    }

    #[test]
    fn the_object_of_the_servers_can_be_added_too() {
        for text in ["{\n  \"a\": 1\n}\n", "{\"a\":1}", "{}"] {
            let servers = format!("{{\"inband\":{SERVER}}}");
            let added = add(text, &[], "mcpServers", &servers).unwrap();
            let value: serde_json::Value = serde_json::from_str(&added).unwrap();
            assert_eq!(value["mcpServers"]["inband"]["args"][0], "shim");
            let without = remove(&added, &["mcpServers"], "inband").unwrap();
            assert_eq!(remove(&without, &[], "mcpServers").unwrap(), text);
        }
    }

    #[test]
    fn any_member_can_go() {
        let text = "{ \"s\": { \"a\": 1, \"b\": {\"}\": 2}, \"c\": 3 } }";
        for (key, left) in [
            ("a", "{ \"s\": { \"b\": {\"}\": 2}, \"c\": 3 } }"),
            ("b", "{ \"s\": { \"a\": 1, \"c\": 3 } }"),
            ("c", "{ \"s\": { \"a\": 1, \"b\": {\"}\": 2} } }"),
        ] {
            assert_eq!(remove(text, &["s"], key).unwrap(), left);
        }
    }

    #[test]
    fn what_is_not_there_changes_nothing() {
        for text in ["", "[]", "{", "{\"mcpServers\": 1}", "{} x"] {
            assert_eq!(add(text, &["mcpServers"], "inband", SERVER), None, "{text}");
            assert_eq!(remove(text, &["mcpServers"], "inband"), None);
        }
        assert_eq!(add(r#"{"a":1}"#, &[], "a", "2"), None);
        assert_eq!(remove(r#"{"a":1}"#, &[], "b"), None);
    }
}
