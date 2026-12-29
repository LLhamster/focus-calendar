fn main() {
    if let Err(error) = focus_calendar::mcp::run_stdio_default() {
        eprintln!("focus-calendar-mcp error: {error}");
        std::process::exit(1);
    }
}
