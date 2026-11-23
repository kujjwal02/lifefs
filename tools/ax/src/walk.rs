//! A breadth-first walk over an app's elements. Each element costs one message to the app: its
//! role, DOM id, description, title and children come in one batched read.

use std::collections::VecDeque;
use std::ops::ControlFlow;

use lifefs_accessibility::{AttributeValue, Element};

use crate::selector::{Selector, TextField};

const WALK_ATTRIBUTES: [&str; 5] = [
    "AXRole",
    "AXDOMIdentifier",
    "AXDescription",
    "AXTitle",
    "AXChildren",
];

/// One element the walk read.
pub struct Seen {
    pub element: Element,
    pub role: Option<String>,
    pub dom_id: Option<String>,
    pub description: Option<String>,
    pub title: Option<String>,
    pub depth: usize,
}

impl Seen {
    #[must_use]
    pub fn matches(&self, selector: &Selector) -> bool {
        let role_holds = selector
            .role
            .as_ref()
            .is_none_or(|role| self.role.as_deref() == Some(role.as_str()));
        let text_holds = selector.text.as_ref().is_none_or(|text| {
            let found = match text.field {
                TextField::DomId => self.dom_id.as_deref(),
                TextField::Description => self.description.as_deref(),
                TextField::Title => self.title.as_deref(),
            };
            text.holds(found)
        });
        role_holds && text_holds
    }

    /// Whether the element carries a text a selector can name.
    #[must_use]
    pub fn is_nameable(&self) -> bool {
        [&self.dom_id, &self.description, &self.title]
            .into_iter()
            .any(|text| text.as_deref().is_some_and(|text| !text.is_empty()))
    }
}

/// How a walk ended.
pub struct WalkEnd<T> {
    pub found: Option<T>,
    pub nodes_read: usize,
}

/// Visits every element under `roots`, breadth first, until `visit` breaks or `max_nodes`
/// elements were read. An element that stopped answering is skipped with its subtree.
pub fn walk<T>(
    roots: Vec<Element>,
    max_nodes: usize,
    mut visit: impl FnMut(&Seen) -> ControlFlow<T>,
) -> WalkEnd<T> {
    let mut queue: VecDeque<(Element, usize)> = roots.into_iter().map(|root| (root, 0)).collect();
    let mut nodes_read = 0;
    while let Some((element, depth)) = queue.pop_front() {
        if nodes_read >= max_nodes {
            break;
        }
        nodes_read += 1;
        let Ok(values) = element.read(&WALK_ATTRIBUTES) else {
            continue;
        };
        let mut values = values.into_iter();
        let mut next_text = || text_of(values.next());
        let seen = Seen {
            role: next_text(),
            dom_id: next_text(),
            description: next_text(),
            title: next_text(),
            element,
            depth,
        };
        if let ControlFlow::Break(found) = visit(&seen) {
            return WalkEnd {
                found: Some(found),
                nodes_read,
            };
        }
        if let Some(AttributeValue::List { elements, .. }) = values.next() {
            queue.extend(elements.into_iter().map(|child| (child, depth + 1)));
        }
    }
    WalkEnd {
        found: None,
        nodes_read,
    }
}

fn text_of(value: Option<AttributeValue>) -> Option<String> {
    match value? {
        AttributeValue::Text(text) => Some(text),
        AttributeValue::Missing
        | AttributeValue::Flag(_)
        | AttributeValue::Number(_)
        | AttributeValue::Element(_)
        | AttributeValue::List { .. }
        | AttributeValue::Other => None,
    }
}
