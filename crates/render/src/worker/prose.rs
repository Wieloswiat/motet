//! Convert Typst's semantic DOM, never its serialized HTML.

use std::io::{self, Write};

use typst_html::{HtmlDocument, HtmlElement, HtmlNode, tag};

use crate::job::{Failure, Job, Node, Prose, Tag};
use crate::world::Sandbox;

pub(super) fn write(mut writer: impl Write, job: Job) -> io::Result<()> {
    let limit = job.limits.max_output_bytes.min(Prose::MAX_BYTES);
    let outcome = compile(job, limit);
    // Escaping and node framing count toward the wire limit. Never write a
    // partial document: callers must be able to fall back to the source.
    let bytes = serde_json::to_vec(&outcome).map_err(io::Error::other)?;
    if outcome.is_ok() && bytes.len() > limit {
        serde_json::to_writer(writer, &Err::<Prose, _>(Failure::TooLarge(limit))).map_err(io::Error::other)
    } else {
        writer.write_all(&bytes)
    }
}

fn unsupported() -> Failure {
    Failure::Source(vec!["cannot preview this source as prose".into()])
}

fn compile(job: Job, limit: usize) -> Result<Prose, Failure> {
    if job.source.len() > job.limits.max_source_bytes {
        return Err(Failure::TooLong(job.limits.max_source_bytes));
    }
    let world = Sandbox::prose(job.source, job.date);
    let warned = typst::compile::<HtmlDocument>(&world);
    // Typst 0.15 emits this notice for every HTML document. Other warnings
    // can mean content was silently omitted, even from a successful export.
    if warned.warnings.iter().any(|w| {
        !w.span.is_detached() || w.message.as_str() != "html export is under active development and incomplete"
    }) {
        return Err(unsupported());
    }
    let document = warned.output.map_err(|_| unsupported())?;
    let root = document.root();
    let [HtmlNode::Element(head), HtmlNode::Element(body)] = root.children.as_slice() else {
        return Err(unsupported());
    };
    // Accept only the compiler's wrappers, not a user-provided document.
    if root.tag != tag::html
        || !root.span.is_detached()
        || head.tag != tag::head
        || !head.span.is_detached()
        || body.tag != tag::body
        || !body.span.is_detached()
        || !body.attrs.0.is_empty()
    {
        return Err(unsupported());
    }
    let mut budget = Budget {
        nodes: Prose::MAX_NODES,
        text: limit,
        limit,
    };
    let nodes = budget.walk(body, 1)?;
    if budget.text == limit {
        return Err(unsupported());
    }
    Ok(Prose { nodes })
}

struct Budget {
    nodes: usize,
    text: usize,
    limit: usize,
}

impl Budget {
    fn walk(&mut self, parent: &HtmlElement, depth: usize) -> Result<Vec<Node>, Failure> {
        let mut nodes = Vec::new();
        for child in &parent.children {
            match child {
                // Introspection markers do not contribute to the rendered DOM.
                HtmlNode::Tag(_) => {}
                HtmlNode::Text(value, _) => {
                    self.text = self
                        .text
                        .checked_sub(value.len())
                        .ok_or(Failure::TooLarge(self.limit))?;
                    if let Some(Node::Text { text }) = nodes.last_mut() {
                        text.push_str(value);
                        continue;
                    }
                    self.claim(depth)?;
                    nodes.push(Node::Text {
                        text: value.to_string(),
                    });
                }
                HtmlNode::Element(elem) if elem.attrs.0.is_empty() => {
                    self.claim(depth)?;
                    let tag = allowed(elem)?;
                    let children = self.walk(elem, depth + 1)?;
                    nodes.push(Node::Element { tag, children });
                }
                HtmlNode::Frame(_) | HtmlNode::Element(_) => return Err(unsupported()),
            }
        }
        Ok(nodes)
    }

    fn claim(&mut self, depth: usize) -> Result<(), Failure> {
        if self.nodes == 0 || depth > Prose::MAX_DEPTH {
            return Err(unsupported());
        }
        self.nodes -= 1;
        Ok(())
    }
}

fn allowed(element: &HtmlElement) -> Result<Tag, Failure> {
    match element.tag {
        tag::p => Ok(Tag::P),
        tag::strong => Ok(Tag::Strong),
        tag::em => Ok(Tag::Em),
        tag::code => Ok(Tag::Code),
        tag::pre => Ok(Tag::Pre),
        tag::blockquote => Ok(Tag::Blockquote),
        tag::ul => Ok(Tag::Ul),
        tag::ol => Ok(Tag::Ol),
        tag::li => Ok(Tag::Li),
        tag::br if element.children.is_empty() => Ok(Tag::Br),
        tag::h2 => Ok(Tag::H2),
        tag::h3 => Ok(Tag::H3),
        _ => Err(unsupported()),
    }
}
