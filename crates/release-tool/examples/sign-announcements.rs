//! Sign an announcement feed offline. The service receives only the resulting envelope.
use std::{env, fs, path::PathBuf};

use anyhow::{Context as _, Result, ensure};
use birchpad_notifications as announcements;
use birchpad_update::manifest;

fn main() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    ensure!(
        args.len() >= 3,
        "usage: sign-announcements INPUT.json OUTPUT.json KEY_FILE [KEY_FILE...]"
    );
    anyhow::ensure!(!args[1].exists(), "output already exists");
    let feed = serde_json::from_slice(&fs::read(&args[0]).context("read feed")?)?;
    let keys = args[2..]
        .iter()
        .map(|path| {
            let contents = fs::read_to_string(path).context("read signing key file")?;
            manifest::parse_signing_key(&contents).map_err(anyhow::Error::msg)
        })
        .collect::<Result<Vec<_>>>()?;
    let envelope = announcements::sign(&feed, &keys).map_err(anyhow::Error::msg)?;
    use std::io::Write as _;
    fs::File::create_new(&args[1])?.write_all(&envelope)?;
    Ok(())
}
