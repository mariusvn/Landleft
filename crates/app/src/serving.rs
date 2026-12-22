//! The server of the open world, and Connect an Editor.

use crate::tool::Tool;

pub const TOOL: Tool = Tool { ..Tool::NONE };

#[derive(Default)]
pub struct State {}
