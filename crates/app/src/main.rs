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
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(cli::run(&args));
}
