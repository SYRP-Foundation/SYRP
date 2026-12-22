// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Makes a key pair, or a key file from the command line.
//!
//! ```text
//! keygen pair <bits> <seed> <seed> <seed>...
//! keygen file <app> <email> <name> <machine numbers> <private key> [<days until expiry>]
//! ```
//!
//! `pair` prints the public key, which goes into the product, and the private key, which must
//! stay secret. Anyone who guesses the seeds has the private key: use at least three random
//! ones, and see `RsaKey::create_key_pair` for its limits. `file` prints a key file. A private
//! key on a command line shows up in shell history and process lists, so a server should call
//! `generate_key_file` with a key it reads from a protected file instead.

use std::error::Error;
use std::process::ExitCode;

use syrp_crypto::RsaKey;
use syrp_sys::{RelativeTime, Time};
use syrp_unlock::key_generation::{generate_expiring_key_file, generate_key_file};

const USAGE: &str = "usage:
  keygen pair <bits> <seed> <seed> <seed>...
  keygen file <app> <email> <name> <machine numbers> <private key> [<days until expiry>]";

/// The text to print, or `None` when the arguments fit neither form.
fn run(args: &[&str]) -> Result<Option<String>, Box<dyn Error>> {
    Ok(Some(match args {
        ["pair", bits, seeds @ ..] if seeds.len() > 2 => {
            let seeds = seeds
                .iter()
                .map(|s| s.parse())
                .collect::<Result<Vec<i32>, _>>()?;
            let (public, private) = RsaKey::create_key_pair(bits.parse()?, &seeds);
            format!("public:  {public}\nprivate: {private}\n")
        }
        ["file", app, email, name, machines, key] => {
            generate_key_file(app, email, name, machines, &RsaKey::from_string(key)?)
        }
        ["file", app, email, name, machines, key, days] => {
            let expiry = Time::now() + RelativeTime::days(days.parse()?);
            let key = RsaKey::from_string(key)?;
            generate_expiring_key_file(app, email, name, machines, expiry, &key)
        }
        _ => return Ok(None),
    }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(Some(text)) => print!("{text}"),
        Ok(None) => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        Err(err) => {
            eprintln!("keygen: {err}");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
