#![forbid(unsafe_code)]

mod attach;
mod cli;
mod container;
mod ctl;
mod launcher;
mod local;
mod login;
mod relay;
mod transfer;

fn main() {
    let args: Result<Vec<String>, _> = std::env::args_os().map(std::ffi::OsString::into_string).collect();
    std::process::exit(match args {
        Ok(args) => cli::run(&args),
        Err(word) => ctl::usage(&format!("{word:?} isn't text, so nothing was done")),
    });
}
