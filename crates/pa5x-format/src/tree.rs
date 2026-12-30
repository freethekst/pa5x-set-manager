//! Tree container: styles (`.stg`), keyboard sets (`.ksc`), pads (`.pdc`), chord sequences (`.csc`).
//!
//! ```text
//! Root   "Root\0"   u16 version(0x0100)  u32 size   <children...>
//! Branch "Branch\0" name "\0"            u32 size   <children...>
//! Leaf   "Leaf\0"   name "\0"            u32 size   <raw bytes>
//! ```
//! Leaves hold Standard MIDI Files and XML descriptors. There are no checksums.
//! Mirrors `tree_parse` / `tree_build` in `kst/kstlib.py`; parsing borrows leaf data from the input.

use crate::util::{be16, be32, latin1_decode, latin1_encode, take};
use crate::{FormatError, Result};
use std::borrow::Cow;

/// Deeper nesting than any real file comes close to; guards the recursive parser.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node<'a> {
    Root { version: u16, children: Vec<Node<'a>> },
    Branch { name: String, children: Vec<Node<'a>> },
    Leaf { name: String, data: Cow<'a, [u8]> },
}

fn cstr(b: &[u8], o: usize) -> Result<(&[u8], usize)> {
    let rest = b.get(o..).ok_or(FormatError::Truncated { offset: o })?;
    let e = rest
        .iter()
        .position(|&c| c == 0)
        .ok_or(FormatError::Truncated { offset: o })?;
    Ok((&rest[..e], o + e + 1))
}

fn parse_list<'a>(b: &'a [u8], mut o: usize, end: usize, depth: usize) -> Result<Vec<Node<'a>>> {
    if depth > MAX_DEPTH {
        return Err(FormatError::Invalid("tree is nested too deeply".into()));
    }
    let child_end = |o: usize, size: usize| -> Result<usize> {
        match o.checked_add(size) {
            Some(e) if e <= end => Ok(e),
            _ => Err(FormatError::Invalid("tree size mismatch".into())),
        }
    };
    let mut out = Vec::new();
    while o < end {
        let (tag, next) = cstr(b, o)?;
        let tag_at = o;
        o = next;
        let node = match tag {
            b"Root" => {
                let version = be16(b, o)?;
                let size = be32(b, o + 2)? as usize;
                o += 6;
                let e = child_end(o, size)?;
                let children = parse_list(b, o, e, depth + 1)?;
                o = e;
                Node::Root { version, children }
            }
            b"Branch" | b"Leaf" => {
                let (name, next) = cstr(b, o)?;
                o = next;
                let size = be32(b, o)? as usize;
                o += 4;
                let e = child_end(o, size)?;
                let name = latin1_decode(name);
                let node = if tag == b"Branch" {
                    Node::Branch { name, children: parse_list(b, o, e, depth + 1)? }
                } else {
                    Node::Leaf { name, data: Cow::Borrowed(take(b, o, size)?) }
                };
                o = e;
                node
            }
            _ => {
                return Err(FormatError::Invalid(format!(
                    "bad tree tag {:?} at {tag_at:#x}",
                    latin1_decode(tag)
                )))
            }
        };
        out.push(node);
    }
    if o != end {
        return Err(FormatError::Invalid("tree size mismatch".into()));
    }
    Ok(out)
}

/// Parse a whole tree file. The result borrows leaf data from `b`.
pub fn parse(b: &[u8]) -> Result<Node<'_>> {
    if !b.starts_with(b"Root\0") {
        return Err(FormatError::WrongMagic { expected: "tree" });
    }
    let mut nodes = parse_list(b, 0, b.len(), 0)?;
    if nodes.len() != 1 {
        return Err(FormatError::Invalid("expected a single Root node".into()));
    }
    Ok(nodes.pop().expect("one node"))
}

impl<'a> Node<'a> {
    /// `"Root"`, `"Branch"` or `"Leaf"`.
    pub fn kind(&self) -> &'static str {
        match self {
            Node::Root { .. } => "Root",
            Node::Branch { .. } => "Branch",
            Node::Leaf { .. } => "Leaf",
        }
    }

    /// Name of a branch or leaf; empty for the root.
    pub fn name(&self) -> &str {
        match self {
            Node::Root { .. } => "",
            Node::Branch { name, .. } | Node::Leaf { name, .. } => name,
        }
    }

    pub fn children(&self) -> &[Node<'a>] {
        match self {
            Node::Root { children, .. } | Node::Branch { children, .. } => children,
            Node::Leaf { .. } => &[],
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Node<'a>>> {
        match self {
            Node::Root { children, .. } | Node::Branch { children, .. } => Some(children),
            Node::Leaf { .. } => None,
        }
    }

    /// Leaf contents; `None` for root and branches.
    pub fn data(&self) -> Option<&[u8]> {
        match self {
            Node::Leaf { data, .. } => Some(data),
            _ => None,
        }
    }

    /// First direct child with this name.
    pub fn find(&self, name: &str) -> Option<&Node<'a>> {
        self.children().iter().find(|c| c.name() == name)
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut Node<'a>> {
        self.children_mut()?.iter_mut().find(|c| c.name() == name)
    }

    /// Follow a path of child names from this node.
    pub fn get(&self, path: &[&str]) -> Option<&Node<'a>> {
        path.iter().try_fold(self, |n, name| n.find(name))
    }

    /// Depth-first visit of this node and everything below it. The path holds the names from the
    /// top down to and including the visited node (the root contributes no name).
    pub fn walk<'s>(&'s self, f: &mut dyn FnMut(&[&'s str], &'s Node<'a>)) {
        fn go<'s, 'a>(
            n: &'s Node<'a>,
            path: &mut Vec<&'s str>,
            f: &mut dyn FnMut(&[&'s str], &'s Node<'a>),
        ) {
            let named = !matches!(n, Node::Root { .. });
            if named {
                path.push(n.name());
            }
            f(path, n);
            for c in n.children() {
                go(c, path, f);
            }
            if named {
                path.pop();
            }
        }
        go(self, &mut Vec::new(), f)
    }

    /// Detach from the input buffer.
    pub fn into_owned(self) -> Node<'static> {
        let own = |c: Vec<Node<'a>>| c.into_iter().map(Node::into_owned).collect();
        match self {
            Node::Root { version, children } => Node::Root { version, children: own(children) },
            Node::Branch { name, children } => Node::Branch { name, children: own(children) },
            Node::Leaf { name, data } => Node::Leaf { name, data: Cow::Owned(data.into_owned()) },
        }
    }

    /// Serialise. A tree that came from [`parse`] rebuilds to the identical bytes.
    pub fn build(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(&mut out)?;
        Ok(out)
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        fn name_bytes(out: &mut Vec<u8>, name: &str) -> Result<()> {
            let b = latin1_encode(name)?;
            if b.contains(&0) {
                return Err(FormatError::Invalid(format!("name {name:?} contains a NUL")));
            }
            out.extend_from_slice(&b);
            out.push(0);
            Ok(())
        }
        fn size(n: usize) -> Result<[u8; 4]> {
            u32::try_from(n)
                .map(u32::to_be_bytes)
                .map_err(|_| FormatError::Invalid("tree node larger than 4 GiB".into()))
        }
        fn body(out: &mut Vec<u8>, children: &[Node<'_>]) -> Result<()> {
            let at = out.len();
            out.extend_from_slice(&[0; 4]);
            for c in children {
                c.write(out)?;
            }
            let n = size(out.len() - at - 4)?;
            out[at..at + 4].copy_from_slice(&n);
            Ok(())
        }
        match self {
            Node::Leaf { name, data } => {
                out.extend_from_slice(b"Leaf\0");
                name_bytes(out, name)?;
                out.extend_from_slice(&size(data.len())?);
                out.extend_from_slice(data);
                Ok(())
            }
            Node::Root { version, children } => {
                out.extend_from_slice(b"Root\0");
                out.extend_from_slice(&version.to_be_bytes());
                body(out, children)
            }
            Node::Branch { name, children } => {
                out.extend_from_slice(b"Branch\0");
                name_bytes(out, name)?;
                body(out, children)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Node<'static> {
        Node::Root {
            version: 0x0100,
            children: vec![
                Node::Branch {
                    name: "Main.ssn".into(),
                    children: vec![Node::Leaf { name: "Main.mid".into(), data: Cow::Borrowed(b"MThd") }],
                },
                Node::Leaf { name: "StageDescription.xml".into(), data: Cow::Borrowed(b"<x/>") },
            ],
        }
    }

    #[test]
    fn build_then_parse_round_trips() {
        let t = sample();
        let b = t.build().unwrap();
        assert!(b.starts_with(b"Root\0\x01\x00"));
        let p = parse(&b).unwrap();
        assert_eq!(p, t);
        assert_eq!(p.build().unwrap(), b);
        assert_eq!(p.get(&["Main.ssn", "Main.mid"]).unwrap().data(), Some(&b"MThd"[..]));
    }

    #[test]
    fn walk_reports_paths() {
        let t = sample();
        let mut seen = Vec::new();
        t.walk(&mut |p, n| seen.push(format!("{}:{}", n.kind(), p.join("/"))));
        assert_eq!(seen, ["Root:", "Branch:Main.ssn", "Leaf:Main.ssn/Main.mid", "Leaf:StageDescription.xml"]);
    }

    #[test]
    fn damaged_input_is_an_error_not_a_panic() {
        let b = sample().build().unwrap();
        for cut in 0..b.len() {
            assert!(parse(&b[..cut]).is_err(), "cut at {cut}");
        }
        let mut bad = b.clone();
        bad[9] ^= 0x40; // root size
        assert!(parse(&bad).is_err());
    }
}
