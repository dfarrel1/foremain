//! Agent bus files, cursors, delivery formatting and the MCP server, shared
//! by the CLI and `abusd`.
//!
//! Designed, not built beyond the layout below: phase 5 ports the bus (design
//! 15). This crate never opens a network socket.

/// Directory under the XDG state base that holds every bus (design 7.1, 11).
pub const BUS_DIR: &str = "agent-bus";

/// The directory of one bus, given the XDG state base directory.
///
/// Bus names come from configuration; a name that could escape the bus
/// directory (empty, `.`, `..`, or containing a path separator) is refused.
pub fn bus_dir(state_home: &str, bus: &str) -> Option<String> {
    let valid = !bus.is_empty() && bus != "." && bus != ".." && !bus.contains(['/', '\\']);
    valid.then(|| format!("{}/{BUS_DIR}/buses/{bus}", state_home.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::bus_dir;

    #[test]
    fn bus_dir_joins_under_state_home() {
        assert_eq!(
            bus_dir("/s/", "team").as_deref(),
            Some("/s/agent-bus/buses/team")
        );
    }

    #[test]
    fn bus_dir_refuses_names_that_escape() {
        for bad in ["", ".", "..", "a/b", "..\\x"] {
            assert_eq!(bus_dir("/s", bad), None, "{bad:?}");
        }
    }
}
