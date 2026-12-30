#[path = "../../build/windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::add("dbcraft-mcp", "DB Craft MCP server for AI agents");
}
