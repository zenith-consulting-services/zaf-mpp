//! A project as a sequence of JSON texts of limited size, for the stream
//! calls of the C interface (see `src/ffi.rs`, which documents the format).
//!
//! Where one text ends and the next begins depends only on the project and the
//! fields asked for, so that a file always gives the same texts.

use serde::Serialize;
use serde_json::Result;

use crate::json::{self, Fields};
use crate::model::{
    Assignment, Calendar, ExternalLink, OtherProject, Project, ProjectProperties, Resource, Task,
    Unread,
};

/// Version of the texts, in the first one as `format`.
const FORMAT: u32 = 1;

/// A text takes no more items once it has this many bytes, so the last item
/// is all that can take it further.
const TEXT_BYTES: usize = 1024 * 1024;

/// A text has at most this many items, counting all its lists.
const TEXT_ITEMS: usize = 5_000;

/// What is left to write of a project.
pub(crate) struct Texts {
    fields: Fields,
    /// What only the first text has.
    start: Option<(Counts, ProjectProperties)>,
    calendars: Pending<Calendar>,
    resources: Pending<Resource>,
    other_projects: Pending<OtherProject>,
    external_links: Pending<ExternalLink>,
    unread: Pending<Unread>,
    tasks: Pending<Task>,
    assignments: Pending<Assignment>,
}

/// How many items each list has in all.
#[derive(Serialize)]
struct Counts {
    calendars: usize,
    resources: usize,
    other_projects: usize,
    external_links: usize,
    unread: usize,
    tasks: usize,
    assignments: usize,
}

impl Texts {
    pub(crate) fn new(project: Project, fields: Fields) -> Texts {
        // Every field is named, so that a new one cannot be forgotten here.
        let Project {
            properties,
            calendars,
            tasks,
            resources,
            assignments,
            other_projects,
            external_links,
            unread,
        } = project;
        let counts = Counts {
            calendars: calendars.len(),
            resources: resources.len(),
            other_projects: other_projects.len(),
            external_links: external_links.len(),
            unread: unread.len(),
            tasks: tasks.len(),
            assignments: assignments.len(),
        };
        Texts {
            fields,
            start: Some((counts, properties)),
            calendars: Pending::new(calendars),
            resources: Pending::new(resources),
            other_projects: Pending::new(other_projects),
            external_links: Pending::new(external_links),
            unread: Pending::new(unread),
            tasks: Pending::new(tasks),
            assignments: Pending::new(assignments),
        }
    }

    fn is_finished(&self) -> bool {
        self.start.is_none()
            && self.calendars.is_empty()
            && self.resources.is_empty()
            && self.other_projects.is_empty()
            && self.external_links.is_empty()
            && self.unread.is_empty()
            && self.tasks.is_empty()
            && self.assignments.is_empty()
    }

    /// The next text, `None` after the last one.
    pub(crate) fn next(&mut self) -> Result<Option<Vec<u8>>> {
        if self.is_finished() {
            return Ok(None);
        }
        let mut text = Text {
            json: Vec::with_capacity(TEXT_BYTES + TEXT_BYTES / 16),
            fields: self.fields,
            items: 0,
            list_empty: self.start.is_some() && self.fields == Fields::All,
        };
        text.json.extend_from_slice(b"{\"ok\":{");
        if let Some((counts, properties)) = self.start.take() {
            text.field("format", &FORMAT)?;
            text.field("counts", &counts)?;
            text.field("properties", &properties)?;
        }
        // The short lists come first: tasks refer to some of them.
        text.list("calendars", &mut self.calendars)?;
        text.list("resources", &mut self.resources)?;
        text.list("other_projects", &mut self.other_projects)?;
        text.list("external_links", &mut self.external_links)?;
        text.list("unread", &mut self.unread)?;
        text.list("tasks", &mut self.tasks)?;
        text.list("assignments", &mut self.assignments)?;
        text.json.extend_from_slice(b"}}");
        Ok(Some(text.json))
    }
}

/// A text being written.
struct Text {
    json: Vec<u8>,
    fields: Fields,
    items: usize,
    /// Whether to write a list that has nothing left as `[]`. Only in the
    /// first text, where that is a list with no items at all.
    list_empty: bool,
}

impl Text {
    fn name(&mut self, name: &str) {
        if self.json.last() != Some(&b'{') {
            self.json.push(b',');
        }
        self.json.push(b'"');
        self.json.extend_from_slice(name.as_bytes());
        self.json.extend_from_slice(b"\":");
    }

    fn field(&mut self, name: &str, value: &impl Serialize) -> Result<()> {
        self.name(name);
        json::write(value, self.fields, &mut self.json)
    }

    fn is_full(&self) -> bool {
        self.json.len() >= TEXT_BYTES || self.items >= TEXT_ITEMS
    }

    /// Write the items that are left of a list, as many as there is room for.
    fn list<T: Serialize>(&mut self, name: &str, items: &mut Pending<T>) -> Result<()> {
        if items.is_empty() {
            if self.list_empty {
                self.name(name);
                self.json.extend_from_slice(b"[]");
            }
            return Ok(());
        }
        if self.is_full() {
            return Ok(());
        }
        self.name(name);
        self.json.push(b'[');
        while !self.is_full() {
            let Some(item) = items.next() else { break };
            json::write(&item, self.fields, &mut self.json)?;
            self.json.push(b',');
            self.items += 1;
        }
        // At least one item was written, and its comma ends the list.
        self.json.pop();
        self.json.push(b']');
        Ok(())
    }
}

/// The items of a list that are not sent yet, last one first. Each is freed
/// once it is sent, and so is the list's own memory, half of it at a time.
struct Pending<T>(Vec<T>);

impl<T> Pending<T> {
    fn new(mut items: Vec<T>) -> Self {
        items.reverse();
        Pending(items)
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn next(&mut self) -> Option<T> {
        let item = self.0.pop();
        if self.0.len() <= self.0.capacity() / 2 {
            self.0.shrink_to_fit();
        }
        item
    }
}
