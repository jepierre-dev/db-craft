//! JSON that remembers where everything is, with the comments and trailing commas some
//! applications allow. It is what makes it possible to change one entry and leave the rest of
//! the file exactly as the user wrote it.
use std::collections::HashSet;

use serde_json::Value;

use super::ClientConfigError;

const MAX_DEPTH: usize = 100;

pub(super) struct Node {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

pub(super) enum Kind {
    Object(Vec<Member>),
    Array(Vec<Node>),
    Scalar(Value),
}

pub(super) struct Member {
    pub key: String,
    pub start: usize,
    pub value: Node,
    /// Position of the comma that follows it, if any.
    pub comma: Option<usize>,
}

impl Node {
    pub fn members(&self) -> Option<&[Member]> {
        match &self.kind {
            Kind::Object(members) => Some(members),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        match &self.kind {
            Kind::Object(members) => {
                let pairs = members.iter().map(|m| (m.key.clone(), m.value.to_value()));
                Value::Object(pairs.collect())
            }
            Kind::Array(items) => items.iter().map(Self::to_value).collect(),
            Kind::Scalar(value) => value.clone(),
        }
    }
}

pub(super) fn parse(text: &str) -> Result<Node, ClientConfigError> {
    let mut parser = Parser { text, pos: 0 };
    let node = parser.skip().and_then(|()| parser.value(0));
    let end = node.and_then(|node| {
        parser.skip()?;
        (parser.pos == text.len()).then_some(node)
    });
    end.ok_or_else(|| {
        let line = 1 + text[..parser.pos].matches('\n').count();
        ClientConfigError::not_understood(format!("no es JSON válido, línea {line}"))
    })
}

struct Parser<'a> {
    text: &'a str,
    /// Always at a character boundary.
    pos: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.pos += token.len();
        }
        found
    }

    /// Spaces and comments. `None` if a comment has no end.
    fn skip(&mut self) -> Option<()> {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start_matches([' ', '\t', '\r', '\n']);
            self.pos += rest.len() - trimmed.len();
            if self.eat("//") {
                self.pos += self.rest().find('\n').unwrap_or(self.rest().len());
            } else if self.eat("/*") {
                self.pos += self.rest().find("*/")? + 2;
            } else {
                return Some(());
            }
        }
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        let start = self.pos;
        let kind = if self.eat("{") {
            Kind::Object(self.object(depth)?)
        } else if self.eat("[") {
            Kind::Array(self.array(depth)?)
        } else if self.rest().starts_with('"') {
            Kind::Scalar(Value::String(self.string()?))
        } else {
            let rest = self.rest();
            let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
            let len = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
            let scalar = serde_json::from_str(&rest[..len]).ok()?;
            self.pos += len;
            Kind::Scalar(scalar)
        };
        Some(Node {
            start,
            end: self.pos,
            kind,
        })
    }

    fn object(&mut self, depth: usize) -> Option<Vec<Member>> {
        let mut members = Vec::new();
        let mut keys = HashSet::new();
        loop {
            self.skip()?;
            if self.eat("}") {
                return Some(members);
            }
            let start = self.pos;
            let key = self.string()?;
            // Which of the two counts depends on who reads it.
            if !keys.insert(key.clone()) {
                return None;
            }
            self.skip()?;
            if !self.eat(":") {
                return None;
            }
            self.skip()?;
            let value = self.value(depth + 1)?;
            self.skip()?;
            let comma = self.pos;
            let has_comma = self.eat(",");
            members.push(Member {
                key,
                start,
                value,
                comma: has_comma.then_some(comma),
            });
            if !has_comma {
                return self.eat("}").then_some(members);
            }
        }
    }

    fn array(&mut self, depth: usize) -> Option<Vec<Node>> {
        let mut items = Vec::new();
        loop {
            self.skip()?;
            if self.eat("]") {
                return Some(items);
            }
            items.push(self.value(depth + 1)?);
            self.skip()?;
            if !self.eat(",") {
                return self.eat("]").then_some(items);
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let bytes = self.text.as_bytes();
        if bytes.get(self.pos) != Some(&b'"') {
            return None;
        }
        let mut end = self.pos + 1;
        while *bytes.get(end)? != b'"' {
            end += if bytes[end] == b'\\' { 2 } else { 1 };
        }
        let string = serde_json::from_str(self.text.get(self.pos..=end)?).ok()?;
        self.pos = end + 1;
        Some(string)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_what_applications_accept_and_nothing_else() {
        let text =
            "// a\n{ \"a\\\"ñ\": [1, -2.5e3, true, null,], /* } */ \"b\": {\"c\": \"//\"}, }\n";
        let expected = json!({ "a\"ñ": [1, -2.5e3, true, null], "b": { "c": "//" } });
        assert_eq!(parse(text).unwrap().to_value(), expected);

        let deep = "[".repeat(100_000);
        for wrong in [
            "",
            "{",
            "{,}",
            "{\"a\" 1}",
            "{\"a\":1 \"b\":2}",
            "{\"a\":1}}",
            "{\"a\":1,\"a\":2}",
            "{a:1}",
            "{\"a\":\"x\\\"}",
            "{} /*",
            "[1,,2]",
            "{\"a\":01}",
            "\"ñ\\",
            &deep,
        ] {
            assert!(parse(wrong).is_err(), "{wrong:.20}");
        }
    }
}
