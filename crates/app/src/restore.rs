//! Undoing a changeset, restore points.

use crate::tool::Tool;

pub const TOOL: Tool = Tool { ..Tool::NONE };

#[derive(Default)]
pub struct State {}
