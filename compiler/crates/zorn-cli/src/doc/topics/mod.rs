//! Guide topics, one module per group, in guide order.

use super::model::*;

mod core;
mod data;
mod live;
mod native;
mod projects;
mod tools;

/// Every group in guide order; topics keep their order inside a group.
pub const GROUPS: &[&[Topic]] = &[core::TOPICS, data::TOPICS, projects::TOPICS, live::TOPICS, native::TOPICS, tools::TOPICS];
