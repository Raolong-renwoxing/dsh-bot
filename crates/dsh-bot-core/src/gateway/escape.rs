#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeCommand {
    Stop,
    Reset,
    Status,
}

/// Hard escape hatches bypass the LLM completely even while a turn is running.
pub fn parse_escape_command(text: &str) -> Option<EscapeCommand> {
    match text.trim().to_lowercase().as_str() {
        "/stop" => Some(EscapeCommand::Stop),
        "/reset" => Some(EscapeCommand::Reset),
        "/status" => Some(EscapeCommand::Status),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_escape_commands() {
        assert_eq!(parse_escape_command("/stop"), Some(EscapeCommand::Stop));
        assert_eq!(parse_escape_command("  /RESET  "), Some(EscapeCommand::Reset));
        assert_eq!(parse_escape_command("/status"), Some(EscapeCommand::Status));
        assert_eq!(parse_escape_command("/stop now"), None);
        assert_eq!(parse_escape_command("帮我停一下"), None);
    }
}
