//! CLI for validating/building `.synth` sources and listing role effects.

use anyhow::Result;

pub fn run(args: &[String]) -> Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };
    let rest = &args[1..];
    match sub {
        "build" => crate::synth::builder::run(rest),
        "list" => crate::synth::builder::run_list(),
        "--help" | "-h" | "help" => { print_help(); Ok(()) }
        other => anyhow::bail!("unknown synth subcommand '{other}' (try: build, list)"),
    }
}

fn print_help() {
    println!("usage: circolate synth <build <dir> [--out FILE.synthpack] | list>\n\n\
              .synth files are Circolate-native effect definitions (data, not binaries).");
}
