//! A cursor over a byte slice that records every field it reads into a group tree.

use super::fields::{hex_dump, prettify};
use super::model::{Field, Group, Kind, ParseError};

pub type Result<T> = std::result::Result<T, ParseError>;

pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Absolute file offset of `data[0]`.
    base: u64,
    stack: Vec<Group>,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8], base: u64, title: &str) -> Self {
        Self { data, pos: 0, base, stack: vec![Group::new(title)] }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn abs_pos(&self) -> u64 {
        self.base + self.pos as u64
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn err(&self, msg: impl Into<String>) -> ParseError {
        ParseError { msg: msg.into(), offset: self.abs_pos() }
    }

    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        if self.remaining() < len {
            return Err(self.err(format!(
                "unexpected end of data: needed {len} bytes, {} left",
                self.remaining()
            )));
        }
        let s = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(s)
    }

    /// Read a text field with a display kind; returns the trimmed value.
    pub fn fk(&mut self, tag: &str, name: &str, len: usize, kind: Kind) -> Result<String> {
        let offset = self.abs_pos();
        let raw_bytes = self.bytes(len)?;
        let raw = match kind {
            Kind::Rgb => hex_dump_compact(raw_bytes),
            _ => String::from_utf8_lossy(raw_bytes).trim_end().to_string(),
        };
        let pretty = match kind {
            Kind::Rgb => Some(format!("#{}", raw.to_uppercase())),
            _ => prettify(kind, &raw),
        };
        let value = raw.trim().to_string();
        self.push_field(Field { tag: tag.into(), name: name.into(), raw, pretty, offset, len });
        Ok(value)
    }

    pub fn f(&mut self, tag: &str, name: &str, len: usize) -> Result<String> {
        self.fk(tag, name, len, Kind::Text)
    }

    pub fn fe(&mut self, tag: &str, name: &str, len: usize, table: super::fields::Table) -> Result<String> {
        self.fk(tag, name, len, Kind::Enum(table))
    }

    /// Read a numeric field. Blank values read as 0.
    pub fn num(&mut self, tag: &str, name: &str, len: usize) -> Result<u64> {
        self.num_k(tag, name, len, Kind::Int)
    }

    pub fn num_k(&mut self, tag: &str, name: &str, len: usize, kind: Kind) -> Result<u64> {
        let at = self.abs_pos();
        let v = self.fk(tag, name, len, kind)?;
        if v.is_empty() {
            return Ok(0);
        }
        v.parse::<u64>().map_err(|_| ParseError {
            msg: format!("{tag} should be a number but is \"{v}\""),
            offset: at,
        })
    }

    /// Read a field whose value is computed from its bytes; `f` returns (value, raw text).
    pub fn custom(
        &mut self,
        tag: &str,
        name: &str,
        len: usize,
        f: impl FnOnce(&[u8]) -> (String, Option<String>),
    ) -> Result<String> {
        let offset = self.abs_pos();
        let b = self.bytes(len)?;
        let (value, raw) = f(b);
        let raw = raw.unwrap_or_else(|| value.clone());
        self.push_field(Field { tag: tag.into(), name: name.into(), raw, pretty: Some(value.clone()), offset, len });
        Ok(value)
    }

    /// Record a binary blob as a field with a hex/text preview.
    pub fn blob(&mut self, tag: &str, name: &str, len: usize) -> Result<&'a [u8]> {
        let offset = self.abs_pos();
        let b = self.bytes(len)?;
        let raw = if len <= 48 { hex_dump_compact(b) } else { format!("{len} bytes") };
        let pretty = (len > 0).then(|| super::fields::preview_bytes(b, 512));
        self.push_field(Field { tag: tag.into(), name: name.into(), raw, pretty, offset, len });
        Ok(b)
    }

    fn push_field(&mut self, f: Field) {
        self.stack.last_mut().expect("group stack").fields.push(f);
    }

    pub fn begin(&mut self, title: impl Into<String>) {
        self.stack.push(Group::new(title));
    }

    pub fn begin_collapsed(&mut self, title: impl Into<String>) {
        let mut g = Group::new(title);
        g.collapsed = true;
        self.stack.push(g);
    }

    pub fn end(&mut self) {
        if self.stack.len() > 1 {
            let g = self.stack.pop().unwrap();
            self.stack.last_mut().unwrap().groups.push(g);
        }
    }

    /// Attach an already-built group to the current one.
    pub fn attach(&mut self, g: Group) {
        self.stack.last_mut().unwrap().groups.push(g);
    }

    pub fn current_mut(&mut self) -> &mut Group {
        self.stack.last_mut().unwrap()
    }

    /// Close every open group and return the root, recording `error` if parsing stopped early.
    pub fn finish(mut self, error: Option<&ParseError>) -> Group {
        if let Some(e) = error {
            self.stack.last_mut().unwrap().note = Some(format!("Parsing stopped: {e}"));
        }
        while self.stack.len() > 1 {
            self.end();
        }
        let mut root = self.stack.pop().unwrap();
        if let Some(e) = error {
            if root.note.is_none() {
                root.note = Some(format!("Parsing stopped: {e}"));
            }
        }
        root
    }
}

fn hex_dump_compact(b: &[u8]) -> String {
    if b.len() > 48 {
        return hex_dump(b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}
