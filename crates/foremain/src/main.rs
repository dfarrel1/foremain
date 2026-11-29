use std::process::ExitCode;

fn main() -> ExitCode {
    foremain::main_with(std::env::args_os())
}
