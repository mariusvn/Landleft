//! The server of the open world, and Connect an Editor.

use crate::tool::Tool;

pub const TOOL: Tool = Tool { ..Tool::NONE };

#[derive(Default)]
pub struct State {}
impl crate::app::App {
    /// Of the page of the running server; None while it is stopped. To be filled by block W1.
    pub fn server_address(&self) -> Option<String> {
        None
    }
}
